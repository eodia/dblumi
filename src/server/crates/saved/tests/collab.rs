use std::{collections::HashMap, sync::Arc, time::Duration};

use chrono::Utc;
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::AsyncReadExt as _,
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};
use yrs::{
    encoding::{
        read::{Cursor, Read},
        write::Write,
    },
    updates::{decoder::Decode, encoder::Encode},
    Any, Array, Doc, GetString, ReadTxn, StateVector, Text, Transact, Update,
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const QUERY: &str = "aaaaaaaa-0000-4000-8000-000000000001";

struct Server {
    addr: std::net::SocketAddr,
    db: Db,
}

async fn start() -> Server {
    let db = Db::open_test();
    db.call(|c| {
        for (id, name) in [("u-alice", "Alice"), ("u-bob", "Bob"), ("u-eve", "Eve")] {
            c.execute(
                "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, 'editor')",
                params![id, format!("{id}@example.com"), name],
            )?;
        }
        c.execute(
            "INSERT INTO saved_queries (id, name, sql, created_by, created_at, updated_at) VALUES (?, 'Q', 'select 1', 'u-alice', 'now', 'now')",
            params![QUERY],
        )?;
        c.execute("INSERT INTO query_users (query_id, user_id, collaborative) VALUES (?, 'u-bob', 1)", params![QUERY])?;
        c.execute("INSERT INTO query_users (query_id, user_id, collaborative) VALUES (?, 'u-eve', 0)", params![QUERY])
    })
    .await
    .unwrap();
    let app = dblumi_saved::routes().with_state(AppState::new(Config::for_tests(), db.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Server { addr, db }
}

fn token(user: &str) -> String {
    jwt::sign(&Config::for_tests().jwt_secret, user, &format!("{user}@example.com"), "editor", Utc::now())
}

async fn connect(server: &Server, user: &str) -> Socket {
    let url = format!("ws://{}/ws/collab/{QUERY}?token={}", server.addr, token(user));
    connect_async(url).await.unwrap().0
}

/// The next binary message, as (message type, payload after the type).
async fn next(socket: &mut Socket) -> (u64, Vec<u8>) {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), socket.next()).await.expect("no message").unwrap().unwrap();
        if let Message::Binary(data) = msg {
            let mut cursor = Cursor::new(&data);
            let kind: u64 = cursor.read_var().unwrap();
            return (kind, data[cursor.next..].to_vec());
        }
    }
}

/// The next sync message of the given sub-type, skipping awareness messages.
async fn next_sync(socket: &mut Socket, sub: u64) -> Vec<u8> {
    loop {
        let (kind, payload) = next(socket).await;
        if kind != 0 {
            continue;
        }
        let mut cursor = Cursor::new(&payload);
        let got: u64 = cursor.read_var().unwrap();
        assert_eq!(got, sub);
        return cursor.read_buf().unwrap().to_vec();
    }
}

fn sync_message(sub: u64, buf: &[u8]) -> Message {
    let mut out = Vec::new();
    out.write_var(0u64);
    out.write_var(sub);
    out.write_buf(buf);
    Message::Binary(out.into())
}

/// Connects a client and syncs its document with the server's.
async fn client(server: &Server, user: &str) -> (Socket, Doc) {
    let mut socket = connect(server, user).await;
    let doc = Doc::new();
    // Server step 1 comes first; answer it, then ask for the server's state.
    let server_sv = next_sync(&mut socket, 0).await;
    let sv = StateVector::decode_v1(&server_sv).unwrap();
    let update = doc.transact().encode_state_as_update_v1(&sv);
    socket.send(sync_message(1, &update)).await.unwrap();
    let own_sv = doc.transact().state_vector().encode_v1();
    socket.send(sync_message(0, &own_sv)).await.unwrap();
    let step2 = next_sync(&mut socket, 1).await;
    doc.transact_mut().apply_update(Update::decode_v1(&step2).unwrap());
    (socket, doc)
}

fn sql_of(doc: &Doc) -> String {
    let text = doc.get_or_insert_text("sql");
    let txn = doc.transact();
    text.get_string(&txn)
}

/// Applies a local change and sends it to the server as a sync update.
async fn edit(socket: &mut Socket, doc: &Doc, change: impl FnOnce(&Doc)) {
    let before = doc.transact().state_vector();
    change(doc);
    let update = doc.transact().encode_state_as_update_v1(&before);
    socket.send(sync_message(2, &update)).await.unwrap();
}

async fn messages(db: &Db) -> Vec<(String, String)> {
    db.call(|c| {
        c.query_all("SELECT user_id, content FROM collab_messages ORDER BY created_at", params![], |s| {
            Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?))
        })
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn clients_share_the_sql_and_persist_the_chat() {
    let server = start().await;
    let (mut alice, alice_doc) = client(&server, "u-alice").await;
    let (mut bob, bob_doc) = client(&server, "u-bob").await;
    assert_eq!(sql_of(&alice_doc), "select 1");
    assert_eq!(sql_of(&bob_doc), "select 1");

    edit(&mut alice, &alice_doc, |doc| {
        let text = doc.get_or_insert_text("sql");
        text.insert(&mut doc.transact_mut(), 8, " + 1");
    })
    .await;
    let update = next_sync(&mut bob, 2).await;
    bob_doc.transact_mut().apply_update(Update::decode_v1(&update).unwrap());
    assert_eq!(sql_of(&bob_doc), "select 1 + 1");

    // Chat items are stored under the socket's user, whatever they claim.
    let long = "\u{e9}".repeat(4100);
    edit(&mut bob, &bob_doc, |doc| {
        let chat = doc.get_or_insert_array("chat");
        let item = HashMap::from([
            ("userId".to_string(), Any::from("u-alice")),
            ("content".to_string(), Any::from(long.as_str())),
        ]);
        chat.push_back(&mut doc.transact_mut(), Any::Map(Arc::new(item)));
    })
    .await;
    let mut stored = Vec::new();
    for _ in 0..100 {
        stored = messages(&server.db).await;
        if !stored.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(stored, [("u-bob".to_string(), "\u{e9}".repeat(4000))]);
    // Alice got the chat item too.
    let update = next_sync(&mut alice, 2).await;
    alice_doc.transact_mut().apply_update(Update::decode_v1(&update).unwrap());
    assert_eq!(alice_doc.get_or_insert_array("chat").len(&alice_doc.transact()), 1);

    // Once everyone left, the document is reloaded from the database.
    alice.close(None).await.unwrap();
    bob.close(None).await.unwrap();
    drop((alice, bob));
    server.db.call(|c| c.execute("UPDATE saved_queries SET sql = 'select 42' WHERE id = ?", params![QUERY])).await.unwrap();
    let mut reloaded = String::new();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (socket, doc) = client(&server, "u-alice").await;
        reloaded = sql_of(&doc);
        drop(socket);
        if reloaded == "select 42" {
            break;
        }
    }
    assert_eq!(reloaded, "select 42");
}

#[tokio::test]
async fn awareness_is_broadcast_and_removed_on_close() {
    let server = start().await;
    let (mut alice, _) = client(&server, "u-alice").await;
    let (mut bob, _) = client(&server, "u-bob").await;

    // Bob announces himself as client 77.
    let mut update = Vec::new();
    update.write_var(1u64);
    update.write_var(77u64);
    update.write_var(1u64);
    update.write_string(r#"{"user":{"name":"Bob"}}"#);
    let mut msg = Vec::new();
    msg.write_var(1u64);
    msg.write_buf(&update);
    bob.send(Message::Binary(msg.into())).await.unwrap();

    let awareness = |payload: Vec<u8>| -> Vec<(u64, u64, String)> {
        let mut outer = Cursor::new(&payload);
        let buf = outer.read_buf().unwrap().to_vec();
        let mut cursor = Cursor::new(&buf);
        let n: u64 = cursor.read_var().unwrap();
        (0..n)
            .map(|_| {
                let client: u64 = cursor.read_var().unwrap();
                let clock: u64 = cursor.read_var().unwrap();
                (client, clock, cursor.read_string().unwrap().to_string())
            })
            .collect()
    };
    let mut seen = loop {
        let (kind, payload) = next(&mut alice).await;
        if kind == 1 {
            let states = awareness(payload);
            if states.iter().any(|s| s.0 == 77) {
                break states;
            }
        }
    };
    assert_eq!(seen, [(77, 1, r#"{"user":{"name":"Bob"}}"#.to_string())]);

    bob.close(None).await.unwrap();
    seen = loop {
        let (kind, payload) = next(&mut alice).await;
        if kind == 1 {
            break awareness(payload);
        }
    };
    // Remote states are removed without bumping their clock, as in y-protocols.
    assert_eq!(seen, [(77, 1, "null".to_string())]);
}

async fn raw(server: &Server, path: &str) -> String {
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out)).await.expect("connection left open");
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn refuses_bad_upgrades_like_node() {
    let server = start().await;
    assert_eq!(raw(&server, &format!("/ws/collab/{}?token=x", QUERY.to_uppercase())).await, "");
    assert!(raw(&server, &format!("/ws/collab/{QUERY}")).await.starts_with("HTTP/1.1 401 Unauthorized\r\n"));
    assert!(raw(&server, &format!("/ws/collab/{QUERY}?token=")).await.starts_with("HTTP/1.1 401 Unauthorized\r\n"));
    assert!(raw(&server, &format!("/ws/collab/{QUERY}?token=garbage")).await.starts_with("HTTP/1.1 403 Forbidden\r\n"));
    let eve = token("u-eve");
    assert!(raw(&server, &format!("/ws/collab/{QUERY}?token={eve}")).await.starts_with("HTTP/1.1 403 Forbidden\r\n"));
    let alice = token("u-alice");
    let missing = "aaaaaaaa-0000-4000-8000-000000000002";
    assert!(raw(&server, &format!("/ws/collab/{missing}?token={alice}")).await.starts_with("HTTP/1.1 403 Forbidden\r\n"));
}
