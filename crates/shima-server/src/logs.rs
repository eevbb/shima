//! Logs: each request to a provider, as sent, and its response, as it
//! comes. In memory only: the latest [`MAX_ENTRIES`], up to [`MAX_BYTES`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use shima_protocol::UserId;
use shima_protocol::connections::ProviderKind;
use shima_protocol::logs::{LogEntry, LogResponse, LogState, LogSummary, LogWhat};
use shima_protocol::ws::Resource;
use shima_providers::Wire;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::users::now_ms;

/// How many are kept; older ones go.
pub const MAX_ENTRIES: usize = 50;
/// How much text they keep in all; older ones go first.
pub const MAX_BYTES: usize = 64 << 20;
/// How often open tabs hear of a response coming in, at most.
const TICK: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub struct LogStore(Arc<Shared>);

struct Shared {
    entries: Mutex<VecDeque<Record>>,
    /// Something changed that open tabs haven't been told of.
    dirty: AtomicBool,
    changes: broadcast::Sender<Resource>,
}

struct Record {
    owner: UserId,
    summary: LogSummary,
    started: Instant,
    url: String,
    request: String,
    response: Vec<u8>,
}

impl Record {
    fn size(&self) -> usize {
        self.request.len() + self.response.len()
    }

    fn entry(&self) -> LogEntry {
        LogEntry {
            summary: self.summary.clone(),
            url: self.url.clone(),
            request: self.request.clone(),
            response: String::from_utf8_lossy(&self.response).into_owned(),
        }
    }
}

/// What a request is to: the connection, its provider and the model.
pub struct Target<'a> {
    pub connection: &'a str,
    pub provider: ProviderKind,
    pub model: &'a str,
}

impl LogStore {
    /// A store that tells `changes` when its list changes. Must be made in
    /// a Tokio runtime: it tells of responses coming in on a timer.
    pub fn new(changes: broadcast::Sender<Resource>) -> Self {
        let store = Self(Arc::new(Shared {
            entries: Mutex::new(VecDeque::new()),
            dirty: AtomicBool::new(false),
            changes,
        }));
        let weak: Weak<Shared> = Arc::downgrade(&store.0);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICK);
            loop {
                tick.tick().await;
                let Some(shared) = weak.upgrade() else { break };
                if shared.dirty.swap(false, Ordering::Relaxed) {
                    let _ = shared.changes.send(Resource::Logs);
                }
            }
        });
        store
    }

    fn with<T>(&self, f: impl FnOnce(&mut VecDeque<Record>) -> T) -> T {
        f(&mut self.0.entries.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn changed(&self) {
        self.0.dirty.store(true, Ordering::Relaxed);
    }

    /// A new log of `owner`'s, for a request about to be sent.
    pub fn start(&self, owner: UserId, what: LogWhat, target: &Target<'_>) -> Uuid {
        let id = Uuid::new_v4();
        let record = Record {
            owner,
            summary: LogSummary {
                id,
                started_at: now_ms(),
                what,
                connection: target.connection.to_owned(),
                provider: Some(target.provider),
                model: target.model.to_owned(),
                status: None,
                streamed: None,
                state: LogState::Running,
                elapsed_ms: None,
                sent_bytes: 0,
                received_bytes: 0,
            },
            started: Instant::now(),
            url: String::new(),
            request: String::new(),
            response: Vec::new(),
        };
        self.with(|entries| entries.push_front(record));
        self.trim();
        self.changed();
        id
    }

    /// What went over the wire for `id`'s request.
    pub fn tap(&self, id: Uuid, wire: Wire<'_>) {
        self.with(|entries| {
            let Some(r) = entries.iter_mut().find(|r| r.summary.id == id) else { return };
            match wire {
                Wire::Request { url, body } => {
                    // Its query may hold a key.
                    url.split('?').next().unwrap_or(url).clone_into(&mut r.url);
                    r.summary.sent_bytes = body.to_string().len();
                    r.request = serde_json::to_string_pretty(body).unwrap_or_default();
                }
                Wire::Response { status, stream } => {
                    r.summary.status = Some(status);
                    r.summary.streamed = Some(stream);
                }
                Wire::Body(bytes) => {
                    r.response.extend_from_slice(bytes);
                    r.summary.received_bytes = r.response.len();
                }
            }
        });
        self.trim();
        self.changed();
    }

    /// `id`'s request is over.
    pub fn finish(&self, id: Uuid, state: LogState) {
        self.with(|entries| {
            if let Some(r) = entries.iter_mut().find(|r| r.summary.id == id) {
                r.summary.state = state;
                r.summary.elapsed_ms =
                    Some(u64::try_from(r.started.elapsed().as_millis()).unwrap_or(u64::MAX));
            }
        });
        self.changed();
    }

    /// Drop the oldest finished ones past the limits.
    fn trim(&self) {
        self.with(|entries| {
            let mut total: usize = entries.iter().map(Record::size).sum();
            let mut i = entries.len();
            while i > 0 && (entries.len() > MAX_ENTRIES || total > MAX_BYTES) {
                i -= 1;
                if entries[i].summary.state != LogState::Running || entries.len() > MAX_ENTRIES {
                    total -= entries[i].size();
                    entries.remove(i);
                }
            }
        });
    }

    /// `owner`'s logs, newest first.
    pub fn list(&self, owner: UserId) -> Vec<LogSummary> {
        self.with(|entries| entries.iter().filter(|r| r.owner == owner).map(|r| r.summary.clone()).collect())
    }

    pub fn get(&self, owner: UserId, id: Uuid) -> Option<LogEntry> {
        self.with(|entries| {
            entries.iter().find(|r| r.owner == owner && r.summary.id == id).map(Record::entry)
        })
    }

    /// Its response so far.
    pub fn response(&self, owner: UserId, id: Uuid) -> Option<LogResponse> {
        self.with(|entries| {
            entries.iter().find(|r| r.owner == owner && r.summary.id == id).map(|r| LogResponse {
                summary: r.summary.clone(),
                response: String::from_utf8_lossy(&r.response).into_owned(),
            })
        })
    }

    /// Forget `owner`'s finished ones.
    pub fn clear(&self, owner: UserId) {
        self.with(|entries| entries.retain(|r| r.owner != owner || r.summary.state == LogState::Running));
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const TARGET: Target<'static> =
        Target { connection: "Local", provider: ProviderKind::Custom, model: "m" };

    #[tokio::test]
    async fn a_request_and_its_stream_are_kept_for_their_owner() {
        let logs = LogStore::new(broadcast::channel(4).0);
        let (mo, other) = (Uuid::new_v4(), Uuid::new_v4());
        let id = logs.start(mo, LogWhat::ConnectionTest, &TARGET);
        let body = json!({"model": "m", "stream": true});
        logs.tap(id, Wire::Request { url: "http://x/v1/chat?key=secret", body: &body });
        logs.tap(id, Wire::Response { status: 200, stream: true });
        // A character split across chunks comes back whole.
        let text = "data: é\n\n".as_bytes();
        logs.tap(id, Wire::Body(&text[..7]));
        logs.tap(id, Wire::Body(&text[7..]));
        assert_eq!(logs.response(mo, id).unwrap().response, "data: é\n\n");
        assert_eq!(logs.list(mo)[0].state, LogState::Running);
        logs.finish(id, LogState::Done);

        let entry = logs.get(mo, id).unwrap();
        assert_eq!(entry.url, "http://x/v1/chat", "the query, maybe a key, isn't kept");
        assert!(entry.request.contains("\"stream\": true"));
        assert_eq!(entry.summary.status, Some(200));
        assert_eq!(entry.summary.streamed, Some(true));
        assert_eq!(entry.summary.sent_bytes, body.to_string().len());
        assert_eq!(entry.summary.received_bytes, text.len());
        assert!(entry.summary.elapsed_ms.is_some());
        assert!(logs.get(other, id).is_none() && logs.list(other).is_empty(), "others don't see it");
        logs.clear(mo);
        assert!(logs.list(mo).is_empty());
    }

    #[tokio::test]
    async fn only_the_latest_are_kept() {
        let logs = LogStore::new(broadcast::channel(4).0);
        let mo = Uuid::new_v4();
        let running = logs.start(mo, LogWhat::ConnectionTest, &TARGET);
        let ids: Vec<Uuid> = (0..MAX_ENTRIES)
            .map(|_| {
                let id = logs.start(mo, LogWhat::ConnectionTest, &TARGET);
                logs.tap(id, Wire::Body(b"x"));
                logs.finish(id, LogState::Done);
                id
            })
            .collect();
        let kept = logs.list(mo);
        assert_eq!(kept.len(), MAX_ENTRIES);
        assert_eq!(kept[0].id, ids[MAX_ENTRIES - 1], "newest first");
        assert!(kept.iter().all(|s| s.id != running), "past the count even one being answered goes");

        // Past the size, the oldest finished ones go.
        let big = logs.start(mo, LogWhat::ConnectionTest, &TARGET);
        logs.tap(big, Wire::Body(&vec![b'x'; MAX_BYTES]));
        let kept = logs.list(mo);
        assert_eq!(kept[0].id, big);
        assert_eq!(kept.len(), 1, "everything older went to make room");
    }
}
