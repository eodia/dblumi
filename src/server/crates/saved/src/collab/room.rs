//! The open documents: one room per saved query, alive while a client is
//! connected to it.

use std::{
    collections::HashMap,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, Weak,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use dblumi_base::Db;
use tokio::sync::mpsc::UnboundedSender;
use yrs::{
    encoding::{
        read::{Cursor, Read},
        write::Write,
    },
    types::{Change, Value},
    updates::decoder::Decode,
    Any, Doc, Observable, OffsetKind, Options, ReadTxn, StateVector, SubscriptionId, Text, Transact, Update,
};

use super::awareness::{Awareness, Changes, CHECK_INTERVAL_MS};
use crate::service;

const MSG_SYNC: u64 = 0;
const MSG_AWARENESS: u64 = 1;
const SYNC_STEP1: u64 = 0;
const SYNC_STEP2: u64 = 1;
const SYNC_UPDATE: u64 = 2;
/// The longest chat message kept, in UTF-16 code units.
const CHAT_MAX_LEN: usize = 4000;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn sync_message(kind: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.write_var(MSG_SYNC);
    out.write_var(kind);
    out.write_buf(payload);
    out
}

fn awareness_message(update: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(update.len() + 8);
    out.write_var(MSG_AWARENESS);
    out.write_buf(update);
    out
}

/// `content.slice(0, 4000)`.
fn truncate_utf16(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().take(CHAT_MAX_LEN).collect();
    String::from_utf16_lossy(&units)
}

struct Peer {
    conn: u64,
    tx: UnboundedSender<Vec<u8>>,
    /// The awareness clients this connection announced, removed when it closes.
    clients: Vec<u64>,
}

pub struct Room {
    doc: Doc,
    awareness: Awareness,
    peers: Vec<Peer>,
    /// Filled by the document observers during a commit.
    updates: Arc<Mutex<Vec<Vec<u8>>>>,
    chat: Arc<Mutex<Vec<String>>>,
    closed: bool,
}

impl Room {
    fn new(sql: Option<&str>) -> Self {
        let doc = Doc::with_options(Options { offset_kind: OffsetKind::Utf16, ..Options::default() });
        let text = doc.get_or_insert_text("sql");
        if let Some(sql) = sql {
            let mut txn = doc.transact_mut();
            text.insert(&mut txn, 0, sql);
        }

        let chat = Arc::new(Mutex::new(Vec::new()));
        let sink = chat.clone();
        let mut array = doc.get_or_insert_array("chat");
        let _: SubscriptionId = array
            .observe(move |txn, event| {
                for change in event.delta(txn) {
                    let Change::Added(values) = change else { continue };
                    for value in values {
                        if let Value::Any(Any::Map(item)) = value {
                            if let Some(Any::String(content)) = item.get("content") {
                                if !content.is_empty() {
                                    lock(&sink).push(truncate_utf16(content));
                                }
                            }
                        }
                    }
                }
            })
            .into();

        let updates = Arc::new(Mutex::new(Vec::new()));
        let sink = updates.clone();
        let _: SubscriptionId = doc
            .observe_update_v1(move |_, event| lock(&sink).push(event.update.clone()))
            .expect("a new document is not borrowed")
            .into();

        let awareness = Awareness::new(doc.client_id(), now_ms());
        Self { doc, awareness, peers: Vec::new(), updates, chat, closed: false }
    }

    fn send(&self, conn: u64, msg: Vec<u8>) {
        if let Some(peer) = self.peers.iter().find(|p| p.conn == conn) {
            let _ = peer.tx.send(msg);
        }
    }

    fn broadcast(&self, msg: &[u8], except: Option<u64>) {
        for peer in self.peers.iter().filter(|p| Some(p.conn) != except) {
            let _ = peer.tx.send(msg.to_vec());
        }
    }

    fn announce(&self, changes: &Changes) {
        if !changes.is_empty() {
            self.broadcast(&awareness_message(&self.awareness.encode(&changes.clients())), None);
        }
    }

    fn join(&mut self, conn: u64, tx: UnboundedSender<Vec<u8>>) {
        self.peers.push(Peer { conn, tx, clients: Vec::new() });
        let sv = self.doc.transact().state_vector();
        self.send(conn, sync_message(SYNC_STEP1, &yrs::updates::encoder::Encode::encode_v1(&sv)));
        let clients = self.awareness.clients();
        self.send(conn, awareness_message(&self.awareness.encode(&clients)));
    }

    /// Removes the connection; `true` when the room is left empty.
    fn leave(&mut self, conn: u64) -> bool {
        if let Some(i) = self.peers.iter().position(|p| p.conn == conn) {
            let peer = self.peers.remove(i);
            let removed = self.awareness.remove_states(&peer.clients, now_ms());
            self.announce(&Changes { removed, ..Changes::default() });
        }
        if self.peers.is_empty() {
            self.closed = true;
        }
        self.closed
    }

    /// Handles one message of a connection; the chat messages it added.
    pub fn receive(&mut self, conn: u64, data: &[u8]) -> Vec<String> {
        let mut cur = Cursor::new(data);
        let result = match cur.read_var::<u64>() {
            Ok(MSG_SYNC) => self.receive_sync(conn, &mut cur),
            Ok(MSG_AWARENESS) => cur.read_buf().map(<[u8]>::to_vec).map_err(|e| e.to_string()).and_then(|update| {
                let changes = self.awareness.apply_update(&update, now_ms())?;
                if let Some(peer) = self.peers.iter_mut().find(|p| p.conn == conn) {
                    for client in changes.added.iter().chain(&changes.updated) {
                        if *client != self.awareness.client_id() && !peer.clients.contains(client) {
                            peer.clients.push(*client);
                        }
                    }
                }
                self.announce(&changes);
                Ok(())
            }),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            log::warn!("Collab message ignored: {e}");
        }
        std::mem::take(&mut *lock(&self.chat))
    }

    fn receive_sync(&mut self, conn: u64, cur: &mut Cursor) -> Result<(), String> {
        let kind = cur.read_var::<u64>().map_err(|e| e.to_string())?;
        let payload = cur.read_buf().map_err(|e| e.to_string())?.to_vec();
        match kind {
            SYNC_STEP1 => {
                let sv = StateVector::decode_v1(&payload).map_err(|e| e.to_string())?;
                let update = self.doc.transact().encode_state_as_update_v1(&sv);
                self.send(conn, sync_message(SYNC_STEP2, &update));
            }
            SYNC_STEP2 | SYNC_UPDATE => {
                let update = Update::decode_v1(&payload).map_err(|e| e.to_string())?;
                let applied = catch_unwind(AssertUnwindSafe(|| {
                    let mut txn = self.doc.transact_mut();
                    txn.apply_update(update);
                }));
                let updates = std::mem::take(&mut *lock(&self.updates));
                for update in updates {
                    self.broadcast(&sync_message(SYNC_UPDATE, &update), Some(conn));
                }
                if applied.is_err() {
                    return Err("Caught error while handling a Yjs update".into());
                }
            }
            other => return Err(format!("Unknown message type {other}")),
        }
        Ok(())
    }

    fn tick(&mut self) {
        for changes in self.awareness.check(now_ms()) {
            self.announce(&changes);
        }
    }
}

pub type RoomRef = Arc<Mutex<Room>>;

/// The open rooms, by saved query id. Locks are taken hub first, then room.
#[derive(Default)]
pub struct Hub {
    rooms: Mutex<HashMap<String, RoomRef>>,
    next_conn: AtomicU64,
}

impl Hub {
    /// Joins the room of a query, opening it (with the saved SQL) if needed.
    pub async fn join(self: &Arc<Self>, db: &Db, query_id: &str, tx: UnboundedSender<Vec<u8>>) -> Result<(RoomRef, u64), String> {
        let conn = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let mut loaded: Option<Option<String>> = None;
        loop {
            if let Some(room) = self.try_join(query_id, loaded.as_ref(), conn, &tx) {
                return Ok((room, conn));
            }
            let id = query_id.to_string();
            let sql = db.call(move |c| Ok(service::find(c, &id)?.map(|r| r.sql))).await.map_err(|e| format!("{e:?}"))?;
            loaded = Some(sql);
        }
    }

    /// Joins the open room, or opens it once its SQL is `loaded`.
    fn try_join(&self, query_id: &str, loaded: Option<&Option<String>>, conn: u64, tx: &UnboundedSender<Vec<u8>>) -> Option<RoomRef> {
        let mut rooms = lock(&self.rooms);
        let room = match (rooms.get(query_id), loaded) {
            (Some(room), _) => room.clone(),
            (None, Some(sql)) => {
                let room = Arc::new(Mutex::new(Room::new(sql.as_deref())));
                rooms.insert(query_id.to_string(), room.clone());
                spawn_timer(Arc::downgrade(&room));
                log::info!("Collab document created (queryId: {query_id})");
                room
            }
            (None, None) => return None,
        };
        lock(&room).join(conn, tx.clone());
        Some(room)
    }

    pub fn leave(&self, query_id: &str, room: &RoomRef, conn: u64) {
        let mut rooms = lock(&self.rooms);
        if lock(room).leave(conn) && rooms.get(query_id).is_some_and(|r| Arc::ptr_eq(r, room)) {
            rooms.remove(query_id);
            log::info!("Collab document destroyed (queryId: {query_id})");
        }
    }

    pub fn is_open(&self, query_id: &str) -> bool {
        lock(&self.rooms).contains_key(query_id)
    }
}

fn spawn_timer(room: Weak<Mutex<Room>>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(CHECK_INTERVAL_MS));
        interval.tick().await;
        loop {
            interval.tick().await;
            let Some(room) = room.upgrade() else { break };
            let open = {
                let mut room = lock(&room);
                if !room.closed {
                    room.tick();
                }
                !room.closed
            };
            if !open {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_chat_messages_in_utf16_units() {
        assert_eq!(truncate_utf16(&"é".repeat(4001)), "é".repeat(4000));
        let s = format!("{}😀", "a".repeat(3999));
        assert_eq!(truncate_utf16(&s), format!("{}\u{FFFD}", "a".repeat(3999)));
    }
}
