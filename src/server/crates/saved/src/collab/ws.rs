//! The WebSocket endpoint and the upgrade checks of `index.ts`.

use std::{io, sync::Arc};

use axum::{
    body::{Body, Bytes},
    extract::{
        ws::{rejection::WebSocketUpgradeRejection, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    Extension,
};
use dblumi_base::{AppState, Db};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;

use super::{
    auth,
    room::{lock, Hub, RoomRef},
};
use crate::service;

/// Node's `ws` limit on a message.
const MAX_PAYLOAD: usize = 100 * 1024 * 1024;

/// `socket.destroy()`: the connection is cut before any byte of the
/// response is written.
pub fn destroy() -> Response {
    let body = futures_util::stream::once(async {
        Err::<Bytes, _>(io::Error::new(io::ErrorKind::ConnectionAborted, "collab upgrade refused"))
    });
    Response::new(Body::from_stream(body))
}

/// `socket.write('HTTP/1.1 401 Unauthorized\r\n\r\n')` then `destroy()`.
fn refuse(status: StatusCode) -> Response {
    (status, [(header::CONNECTION, "close")]).into_response()
}

/// The id of `/ws/collab/{id}`, matched like `/^\/ws\/collab\/([a-f0-9-]+)$/`.
fn query_id(path: &str) -> Option<&str> {
    path.strip_prefix("/ws/collab/")
        .filter(|id| !id.is_empty() && id.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-')))
}

pub async fn collab_socket(
    State(state): State<AppState>,
    Extension(hub): Extension<Arc<Hub>>,
    uri: Uri,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    // Node only sees upgrade requests here; others went to the web app.
    let ws = match ws {
        Err(rejection) if !headers.contains_key(header::UPGRADE) => return rejection.into_response(),
        other => other,
    };
    let Some(query_id) = query_id(uri.path()) else { return destroy() };
    let token = uri
        .query()
        .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "token").map(|(_, v)| v.into_owned()))
        .filter(|t| !t.is_empty());
    let Some(token) = token else { return refuse(StatusCode::UNAUTHORIZED) };
    let Some(user_id) = auth::authenticate(&state, &token, query_id).await else {
        return refuse(StatusCode::FORBIDDEN);
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };

    let query_id = query_id.to_string();
    log::info!("Collab WebSocket connected (queryId: {query_id}, userId: {user_id})");
    let db = state.db.clone();
    ws.max_message_size(MAX_PAYLOAD)
        .max_frame_size(MAX_PAYLOAD)
        .on_upgrade(move |socket| run(socket, hub, db, query_id, user_id))
}

/// Leaves the room however the connection ends.
struct Leave<'a> {
    hub: &'a Hub,
    query_id: &'a str,
    room: &'a RoomRef,
    conn: u64,
}

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        self.hub.leave(self.query_id, self.room, self.conn);
    }
}

async fn run(socket: WebSocket, hub: Arc<Hub>, db: Db, query_id: String, user_id: String) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if sink.send(Message::Binary(msg.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let (room, conn) = match hub.join(&db, &query_id, tx).await {
        Ok(joined) => joined,
        Err(e) => {
            log::error!("Collab document could not be opened (queryId: {query_id}): {e}");
            return;
        }
    };
    let _leave = Leave { hub: &hub, query_id: &query_id, room: &room, conn };

    while let Some(Ok(msg)) = stream.next().await {
        let data: Vec<u8> = match msg {
            Message::Binary(b) => b.into(),
            Message::Text(t) => t.as_str().as_bytes().to_vec(),
            Message::Close(_) => break,
            _ => continue,
        };
        let chat = lock(&room).receive(conn, &data);
        if !chat.is_empty() {
            persist_chat(db.clone(), query_id.clone(), user_id.clone(), chat);
        }
    }
}

/// Chat messages are saved as written by the socket's user, whatever
/// `userId` the client put in them.
fn persist_chat(db: Db, query_id: String, user_id: String, contents: Vec<String>) {
    tokio::spawn(async move {
        for content in contents {
            let (q, u) = (query_id.clone(), user_id.clone());
            if let Err(e) = db.call(move |c| service::persist_message(c, &q, &u, &content)).await {
                log::error!("Failed to persist chat message (queryId: {query_id}): {e:?}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::query_id;

    #[test]
    fn matches_the_node_path_pattern() {
        assert_eq!(query_id("/ws/collab/6f9619ff-8b86"), Some("6f9619ff-8b86"));
        assert_eq!(query_id("/ws/collab/"), None);
        assert_eq!(query_id("/ws/collab/ABC"), None);
        assert_eq!(query_id("/ws/collab/a/b"), None);
    }
}
