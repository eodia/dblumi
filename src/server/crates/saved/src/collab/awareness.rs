//! The awareness protocol of `y-protocols/awareness` (1.0), which yrs 0.17
//! does not ship: client states as JSON text, ordered like a JS `Map`.

use yrs::encoding::{
    read::{Cursor, Read},
    write::Write,
};

/// y-protocols' `outdatedTimeout`.
pub const OUTDATED_TIMEOUT_MS: u64 = 30_000;
/// The interval of y-protocols' check timer.
pub const CHECK_INTERVAL_MS: u64 = OUTDATED_TIMEOUT_MS / 10;

#[derive(Clone, Copy)]
struct Meta {
    clock: u64,
    last_updated: u64,
}

/// The clients an awareness change concerns: `added.concat(updated, removed)`.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub added: Vec<u64>,
    pub updated: Vec<u64>,
    pub removed: Vec<u64>,
}

impl Changes {
    pub fn clients(&self) -> Vec<u64> {
        self.added.iter().chain(&self.updated).chain(&self.removed).copied().collect()
    }
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

pub struct Awareness {
    client_id: u64,
    /// `(client, JSON state)` in insertion order.
    states: Vec<(u64, String)>,
    meta: Vec<(u64, Meta)>,
}

/// A JSON text decoded to `null` (JSON whitespace around it allowed).
fn is_null(json: &str) -> bool {
    json.trim_matches([' ', '\t', '\n', '\r']) == "null"
}

impl Awareness {
    /// The server's own state starts as `{}`, like `new Awareness(doc)`.
    pub fn new(client_id: u64, now: u64) -> Self {
        Self { client_id, states: vec![(client_id, "{}".into())], meta: vec![(client_id, Meta { clock: 0, last_updated: now })] }
    }

    pub fn client_id(&self) -> u64 {
        self.client_id
    }

    fn state(&self, client: u64) -> Option<&String> {
        self.states.iter().find(|(c, _)| *c == client).map(|(_, s)| s)
    }

    fn meta(&self, client: u64) -> Option<Meta> {
        self.meta.iter().find(|(c, _)| *c == client).map(|(_, m)| *m)
    }

    fn set_state(&mut self, client: u64, state: String) {
        match self.states.iter_mut().find(|(c, _)| *c == client) {
            Some(entry) => entry.1 = state,
            None => self.states.push((client, state)),
        }
    }

    fn delete_state(&mut self, client: u64) {
        self.states.retain(|(c, _)| *c != client);
    }

    fn set_meta(&mut self, client: u64, meta: Meta) {
        match self.meta.iter_mut().find(|(c, _)| *c == client) {
            Some(entry) => entry.1 = meta,
            None => self.meta.push((client, meta)),
        }
    }

    pub fn clients(&self) -> Vec<u64> {
        self.states.iter().map(|(c, _)| *c).collect()
    }

    pub fn has_state(&self, client: u64) -> bool {
        self.state(client).is_some()
    }

    /// `encodeAwarenessUpdate`.
    pub fn encode(&self, clients: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        out.write_var(clients.len() as u64);
        for &client in clients {
            out.write_var(client);
            out.write_var(self.meta(client).map_or(0, |m| m.clock));
            out.write_string(self.state(client).map_or("null", String::as_str));
        }
        out
    }

    /// `applyAwarenessUpdate`. Like the JS code, the entries before a
    /// malformed one stay applied, but nothing is announced.
    pub fn apply_update(&mut self, update: &[u8], now: u64) -> Result<Changes, String> {
        let mut cur = Cursor::new(update);
        let len: u64 = cur.read_var().map_err(|e| e.to_string())?;
        let mut changes = Changes::default();
        for _ in 0..len {
            let client: u64 = cur.read_var().map_err(|e| e.to_string())?;
            let mut clock: u64 = cur.read_var().map_err(|e| e.to_string())?;
            let state = String::from_utf8_lossy(cur.read_buf().map_err(|e| e.to_string())?).into_owned();
            serde_json::from_str::<serde::de::IgnoredAny>(&state).map_err(|e| e.to_string())?;
            let null = is_null(&state);

            let prev_meta = self.meta(client);
            let curr_clock = prev_meta.map_or(0, |m| m.clock);
            if curr_clock < clock || (curr_clock == clock && null && self.has_state(client)) {
                if null {
                    if client == self.client_id && self.has_state(client) {
                        clock += 1;
                    } else {
                        self.delete_state(client);
                    }
                } else {
                    self.set_state(client, state);
                }
                self.set_meta(client, Meta { clock, last_updated: now });
                match (prev_meta, null) {
                    (None, false) => changes.added.push(client),
                    (Some(_), true) => changes.removed.push(client),
                    (_, false) => changes.updated.push(client),
                    (None, true) => {}
                }
            }
        }
        Ok(changes)
    }

    /// `removeAwarenessStates`: the clients whose state was removed.
    pub fn remove_states(&mut self, clients: &[u64], now: u64) -> Vec<u64> {
        let mut removed = Vec::new();
        for &client in clients {
            if self.has_state(client) {
                self.delete_state(client);
                if client == self.client_id {
                    let clock = self.meta(client).map_or(0, |m| m.clock);
                    self.set_meta(client, Meta { clock: clock + 1, last_updated: now });
                }
                removed.push(client);
            }
        }
        removed
    }

    /// One tick of the check timer: the server's own state renewed when half
    /// the timeout has passed, then the outdated remote states removed. Each
    /// change is announced on its own.
    pub fn check(&mut self, now: u64) -> Vec<Changes> {
        let mut out = Vec::new();
        if let (Some(state), Some(meta)) = (self.state(self.client_id).cloned(), self.meta(self.client_id)) {
            if OUTDATED_TIMEOUT_MS / 2 <= now.saturating_sub(meta.last_updated) {
                self.set_state(self.client_id, state);
                self.set_meta(self.client_id, Meta { clock: meta.clock + 1, last_updated: now });
                out.push(Changes { updated: vec![self.client_id], ..Changes::default() });
            }
        }
        let outdated: Vec<u64> = self
            .meta
            .iter()
            .filter(|(c, m)| *c != self.client_id && OUTDATED_TIMEOUT_MS <= now.saturating_sub(m.last_updated) && self.has_state(*c))
            .map(|(c, _)| *c)
            .collect();
        if !outdated.is_empty() {
            let removed = self.remove_states(&outdated, now);
            out.push(Changes { removed, ..Changes::default() });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(entries: &[(u64, u64, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.write_var(entries.len() as u64);
        for (client, clock, state) in entries {
            out.write_var(*client);
            out.write_var(*clock);
            out.write_string(state);
        }
        out
    }

    #[test]
    fn applies_updates_like_y_protocols() {
        let mut a = Awareness::new(1, 0);
        let c = a.apply_update(&update(&[(7, 1, r#"{"user":{"name":"A"}}"#)]), 10).unwrap();
        assert_eq!(c, Changes { added: vec![7], ..Changes::default() });
        // Same clock, non-null state: ignored.
        assert!(a.apply_update(&update(&[(7, 1, r#"{"x":1}"#)]), 11).unwrap().is_empty());
        let c = a.apply_update(&update(&[(7, 2, r#"{"x":1}"#)]), 12).unwrap();
        assert_eq!(c.updated, vec![7]);
        assert_eq!(a.encode(&[7]), update(&[(7, 2, r#"{"x":1}"#)]));
        // Same clock, null state: removal.
        let c = a.apply_update(&update(&[(7, 2, "null")]), 13).unwrap();
        assert_eq!(c.removed, vec![7]);
        assert_eq!(a.clients(), vec![1]);
        assert_eq!(a.encode(&[7]), update(&[(7, 2, "null")]));
        // A remote null for the server's own state only bumps the clock.
        let c = a.apply_update(&update(&[(1, 5, "null")]), 14).unwrap();
        assert_eq!(c.removed, vec![1]);
        assert_eq!(a.encode(&[1]), update(&[(1, 6, "{}")]));
        // An unknown client announced as gone: recorded, not announced.
        assert!(a.apply_update(&update(&[(9, 1, "null")]), 15).unwrap().is_empty());
        assert!(a.apply_update(&update(&[(8, 1, "{")]), 15).is_err());
    }

    #[test]
    fn check_renews_its_own_state_and_drops_outdated_ones() {
        let mut a = Awareness::new(1, 0);
        a.apply_update(&update(&[(7, 1, "{}")]), 1_000).unwrap();
        assert!(a.check(3_000).is_empty());
        assert_eq!(a.check(15_000), vec![Changes { updated: vec![1], ..Changes::default() }]);
        assert_eq!(a.encode(&[1]), update(&[(1, 1, "{}")]));
        assert!(a.check(20_000).is_empty());
        assert_eq!(
            a.check(31_000),
            vec![Changes { updated: vec![1], ..Changes::default() }, Changes { removed: vec![7], ..Changes::default() }]
        );
        assert_eq!(a.remove_states(&[1, 7], 32_000), vec![1]);
        assert_eq!(a.encode(&[1]), update(&[(1, 3, "null")]));
    }
}
