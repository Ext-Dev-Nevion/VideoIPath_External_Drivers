use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy)]
pub struct Log {
    pub level: Level,
    pub node: Option<Uuid>,
    pub device: Option<Uuid>,
    pub backend: Option<Uuid>,
    pub request: Option<i128>,
}

struct Record {
    log: Log,
    level: Level,
    name: &'static str,
    time: OffsetDateTime,
    fields: Value,
}

enum Output {
    Record(Record),
    Flush(oneshot::Sender<()>),
}

static LOGS: OnceLock<Option<SyncSender<Output>>> = OnceLock::new();
static DROPPED: AtomicUsize = AtomicUsize::new(0);

fn start_writer() -> Option<SyncSender<Output>> {
    let (tx, rx) = mpsc::sync_channel(256);
    std::thread::Builder::new()
        .name("videohub-log".into())
        .spawn(move || {
            let output = io::stderr();
            while let Ok(message) = rx.recv() {
                match message {
                    Output::Record(record) => record.write(&mut output.lock()),
                    Output::Flush(ready) => {
                        let _ = output.lock().flush();
                        let _ = ready.send(());
                    }
                }
            }
        })
        .ok()?;
    Some(tx)
}

impl Default for Log {
    fn default() -> Self {
        Self {
            level: Level::Info,
            node: None,
            device: None,
            backend: None,
            request: None,
        }
    }
}

impl Log {
    pub fn event(self, level: Level, name: &'static str, fields: impl FnOnce() -> Value) {
        if level < self.level {
            return;
        }
        if let Some(tx) = LOGS.get_or_init(start_writer)
            && tx
                .try_send(Output::Record(Record {
                    log: self,
                    level,
                    name,
                    time: OffsetDateTime::now_utc(),
                    fields: fields(),
                }))
                .is_err()
        {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub async fn flush() {
        if let Some(Some(tx)) = LOGS.get() {
            let (send, receive) = oneshot::channel();
            if tx.try_send(Output::Flush(send)).is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(100), receive).await;
            }
        }
    }

    pub fn retry(self, event: &'static str, attempt: u32, reason: &'static str, delay: Duration) {
        let level = if attempt <= 1 || attempt.is_multiple_of(30) {
            Level::Warning
        } else {
            Level::Debug
        };
        self.event(
            level,
            event,
            || json!({"attempt":attempt,"reason":reason,"retry_ms":delay.as_millis()}),
        );
    }
}

impl Record {
    fn write(self, output: &mut impl Write) {
        let mut record = self.fields;
        record["time"] = json!(self.time.format(&Rfc3339).expect("UTC timestamp"));
        record["level"] = json!(match self.level {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        });
        record["event"] = json!(self.name);
        record["pid"] = json!(std::process::id());
        record["driver_version"] = json!(env!("CARGO_PKG_VERSION"));
        for (key, id) in [
            ("node_id", self.log.node),
            ("device_session", self.log.device),
            ("backend_session", self.log.backend),
        ] {
            if let Some(id) = id {
                record[key] = json!(id.to_string());
            }
        }
        if let Some(id) = self.log.request {
            record["request_id"] = json!(id);
        }
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped != 0 {
            record["dropped_log_records"] = json!(dropped);
        }
        // Emit each small record as one write. A process stopping while a pipe
        // is backpressured must not leave the prefix of a JSON record behind.
        let mut line = record.to_string();
        line.push('\n');
        let _ = output.write_all(line.as_bytes());
    }
}
