use crate::{
    config::Config,
    device::Device,
    health::Health,
    log::{Level::*, Log},
    model::{Param, Snapshot, Table, Target},
    panel::Setting,
};
use futures_util::{Sink, SinkExt, Stream, StreamExt, stream::FuturesUnordered};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, client_async_tls_with_config,
    tungstenite::{
        Message,
        protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
    },
};
use uuid::Uuid;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const WRITE_BUDGET: Duration = Duration::from_secs(7);
const IDLE: Duration = Duration::from_secs(60);
const MAX_BATCH_ROWS: usize = 32;
const PEER_CLOSED: &str = "site closed";
type SocketError = tokio_tungstenite::tungstenite::Error;

async fn connect(config: &Config) -> Result<Socket, &'static str> {
    let uri = config.request.uri();
    let host = uri
        .host()
        .ok_or("missing site hostname")?
        .trim_matches(['[', ']']);
    let stream = crate::net::connect(host, uri.port_u16().unwrap_or(443))
        .await
        .map_err(|_| "site TCP connect failed")?;
    let limits = WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    // This handshake does not follow redirects. Never format library errors containing headers.
    client_async_tls_with_config(
        config.request.clone(),
        stream,
        Some(limits),
        Some(Connector::Rustls(config.tls.clone())),
    )
    .await
    .map(|(ws, _)| ws)
    .map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == 401 => {
            "unauthorized (401)"
        }
        tokio_tungstenite::tungstenite::Error::Http(_) => "HTTP upgrade rejected",
        _ => "TLS or WebSocket handshake failed",
    })
}

pub async fn backend(config: &Config, device: &Device, health: &Health, log: Log) {
    let mut retry = crate::net::Retry::default();
    loop {
        let (event, reason, log) = match timeout(Duration::from_secs(5), connect(config))
            .await
            .unwrap_or(Err("site connect timeout"))
        {
            Ok(mut ws) => {
                let connected_at = Instant::now();
                let log = Log {
                    backend: Some(Uuid::new_v4()),
                    ..log
                };
                health.backend.set(true);
                log.event(Info, "videoipath.connected", || json!({}));
                let result = exchange(&mut ws, device, log).await;
                health.backend.set(false);
                if connected_at.elapsed() >= Duration::from_secs(30) {
                    retry = Default::default();
                }
                if result.is_ok() {
                    log.event(
                        Info,
                        "videoipath.catalog_refresh",
                        || json!({"reason":"controls_changed"}),
                    );
                    let frame = CloseFrame {
                        code: CloseCode::Normal,
                        reason: "Refresh device structure".into(),
                    };
                    let _ = timeout(Duration::from_millis(500), ws.close(Some(frame))).await;
                    continue;
                }
                ("videoipath.session_lost", result.unwrap_err(), log)
            }
            Err(reason) => ("videoipath.connection_failed", reason, log),
        };
        let (attempt, delay) = retry.next();
        // There is no documented takeover close code. Repeated peer closes may
        // indicate overlap; give Nomad time to remove the previous allocation.
        let delay = if reason == PEER_CLOSED && attempt >= 4 {
            delay + Duration::from_secs(30)
        } else {
            delay
        };
        log.retry(event, attempt, reason, delay);
        sleep(delay).await;
    }
}

fn frame(id: &Value, kind: &str, data: Value) -> Value {
    json!({"message_id":id,"message_type":kind,"data":data})
}

enum Outbound {
    Json(Value),
    Flush,
}

fn enqueue(tx: &mpsc::Sender<Outbound>, payload: Value) -> Result<(), &'static str> {
    tx.try_send(Outbound::Json(payload))
        .map_err(|_| "site outbound queue unavailable")
}

async fn write_socket(
    mut sink: impl Sink<Message, Error = SocketError> + Unpin,
    mut rx: mpsc::Receiver<Outbound>,
) -> Result<(), &'static str> {
    while let Some(outbound) = rx.recv().await {
        timeout(Duration::from_secs(1), async {
            match outbound {
                Outbound::Json(payload) => {
                    sink.send(Message::Text(payload.to_string().into())).await
                }
                Outbound::Flush => sink.flush().await,
            }
        })
        .await
        .map_err(|_| "site write timeout")?
        .map_err(|_| "site write failed")?;
    }
    Ok(())
}

fn read(state: &Snapshot, data: &Value) -> Result<Value, &'static str> {
    let result: Map<_, _> = if data["ids"].is_null() {
        state
            .catalog
            .iter()
            .map(|(id, &p)| (id.clone(), state.value(p)))
            .collect()
    } else {
        let mut values = Map::new();
        for id in data["ids"].as_array().ok_or("Expected parameter IDs")? {
            let key = id.as_str().ok_or("Expected parameter IDs")?;
            if let Some(&p) = state.catalog.get(key) {
                values.insert(key.into(), state.value(p));
            }
        }
        values
    };
    Ok(result.into())
}

struct Write {
    id: Value,
    values: Map<String, Value>,
    received: Instant,
    log: Log,
}
struct Completed {
    response: Value,
    successful: Vec<(Param, Value)>,
}

impl Write {
    async fn run(self, device: &Device) -> Completed {
        let mut failures = Map::new();
        let mut successful = vec![];
        let start = Instant::now();
        let mut remaining = self.values.into_iter().peekable();
        let mut processed = 0;
        while let Some((id, value)) = remaining.next() {
            processed += 1;
            if processed >= MAX_BATCH_ROWS {
                tokio::task::yield_now().await;
                processed = 0;
            }
            let first = match Setting::validate(&device.state.borrow(), &id, &value) {
                Ok(setting) => setting,
                Err(reason) => {
                    failures.insert(id, json!(reason));
                    continue;
                }
            };
            let table = first.target.0;
            let mut ids = vec![id];
            let mut settings = vec![first];
            // Only combine adjacent operations on the same table. A lock followed by a
            // route, or a route followed by a lock, retains its original ordering.
            for _ in 1..MAX_BATCH_ROWS {
                let Some((id, _)) = remaining.peek() else {
                    break;
                };
                if !matches!(device.state.borrow().catalog.get(id), Some(Param::Control(Target(t, _))) if *t == table)
                {
                    break;
                }
                let (id, value) = remaining.next().unwrap();
                processed += 1;
                match Setting::validate(&device.state.borrow(), &id, &value) {
                    Ok(setting) => {
                        ids.push(id);
                        settings.push(setting);
                    }
                    Err(reason) => {
                        failures.insert(id, json!(reason));
                    }
                }
            }
            self.log.event(
                Info,
                "panel.write_requested",
                || json!({"block":table.header(),"targets":settings.len()}),
            );
            let started = Instant::now();
            let outcomes = device
                .set(table, &settings, self.received + WRITE_BUDGET, self.log)
                .await;
            for ((id, setting), outcome) in ids.into_iter().zip(settings).zip(outcomes) {
                match outcome {
                    Ok(outcome) => {
                        successful.push((Param::Control(setting.target), setting.expected));
                        self.log.event(Debug, "panel.write_completed", || json!({
                            "parameter":id,"outcome":outcome,"elapsed_ms":started.elapsed().as_millis()
                        }));
                    }
                    Err(reason) => {
                        self.log
                            .event(Warning, "panel.write_failed", || json!({"reason":reason}));
                        failures.insert(id, json!(reason));
                    }
                }
            }
        }
        self.log.event(
            if failures.is_empty() { Info } else { Warning },
            "panel.set_response",
            || {
                json!({
                    "failed": failures.len(), "queue_ms": (start - self.received).as_millis(),
                    "elapsed_ms": self.received.elapsed().as_millis()
                })
            },
        );
        Completed {
            response: frame(&self.id, "set_dynamic_values", failures.into()),
            successful,
        }
    }
}

struct Notifications {
    advertised: Option<usize>,
    previous: HashMap<Param, Value>,
    held: HashSet<Param>,
}

impl Notifications {
    fn new(state: &mut Snapshot) -> Self {
        state.dirty.clear();
        Self {
            advertised: None,
            previous: state
                .catalog
                .values()
                .map(|&p| (p, state.value(p)))
                .collect(),
            held: HashSet::new(),
        }
    }

    fn delta(&mut self, state: &mut Snapshot) -> Option<Value> {
        self.advertised?;
        let mut delta = Map::new();
        for p in std::mem::take(&mut state.dirty) {
            let held = self.held.contains(&p)
                || match p {
                    Param::SourceLabel(i) => {
                        self.held
                            .contains(&Param::Control(Target(Table::Routes, i)))
                            || self
                                .held
                                .contains(&Param::Control(Target(Table::Inputs, state.source(i))))
                    }
                    Param::LockState(i) => {
                        self.held.contains(&Param::Control(Target(Table::Locks, i)))
                    }
                    _ => false,
                };
            if held {
                state.dirty.insert(p);
                continue;
            }
            let Some(previous) = self.previous.get_mut(&p) else {
                continue;
            };
            let actual = state.value(p);
            if *previous != actual {
                *previous = actual.clone();
                delta.insert(p.id(), actual);
            }
        }
        (!delta.is_empty()).then(|| {
            frame(
                &Value::Null,
                "async_values_changed",
                json!({"location":null,"values":delta}),
            )
        })
    }
}

enum Dispatch {
    Reply(Value),
    Set(Write),
    Ignore,
}

fn dispatch(
    mut request: Value,
    device: &Device,
    notifications: &mut Notifications,
    log: Log,
) -> Result<Dispatch, &'static str> {
    let received = Instant::now();
    let id = &request["message_id"];
    let number = id
        .as_i64()
        .map(i128::from)
        .or_else(|| id.as_u64().map(i128::from));
    let log = Log {
        request: number,
        ..log
    };
    let kind = request["message_type"]
        .as_str()
        .filter(|kind| {
            matches!(
                *kind,
                "error"
                    | "keepalive"
                    | "get_structure"
                    | "get_dynamic_values"
                    | "set_dynamic_values"
                    | "alarms"
            )
        })
        .unwrap_or("unknown");
    log.event(
        if kind == "error" { Warning } else { Debug },
        "videoipath.request",
        || json!({"kind":kind}),
    );
    if kind == "error" {
        return Ok(Dispatch::Ignore);
    }
    number.ok_or("invalid request ID")?;
    let data = &request["data"];
    let result = match kind {
        "keepalive" => return Ok(Dispatch::Reply(request)),
        "get_structure" => {
            let state = device.state.borrow();
            notifications.advertised = Some(state.catalog.len());
            for &p in state.catalog.values() {
                notifications.previous.entry(p).or_insert(Value::Null);
            }
            log.event(
                Info,
                "videoipath.structure_sent",
                || json!({"parameters":state.catalog.len()}),
            );
            Ok(state.structure())
        }
        "alarms" => Ok(json!([])),
        "get_dynamic_values" | "set_dynamic_values"
            if !data.is_object() && !(data.is_null() && kind == "get_dynamic_values") =>
        {
            Err("Expected parameter request object")
        }
        "get_dynamic_values" | "set_dynamic_values" if !data["location"].is_null() => {
            Err("Only device-level parameters are available")
        }
        "get_dynamic_values" => read(&device.state.borrow(), data),
        "set_dynamic_values" if data["values"].is_object() => {
            let id = id.clone();
            let values = std::mem::take(request["data"]["values"].as_object_mut().unwrap());
            return Ok(Dispatch::Set(Write {
                id,
                values,
                received,
                log,
            }));
        }
        "set_dynamic_values" => Err("Expected values object"),
        _ => Err("Unsupported request"),
    };
    Ok(Dispatch::Reply(match result {
        Ok(data) => frame(id, kind, data),
        Err(reason) => frame(id, "error", json!(reason)),
    }))
}

/// One socket writer. At most one active write batch (plus four waiting); reads never join its queue.
async fn exchange(ws: &mut Socket, device: &Device, log: Log) -> Result<(), &'static str> {
    let (sink, stream) = ws.split();
    // At most a small number of bounded-size replies can accumulate behind a slow peer.
    let (tx, rx) = mpsc::channel(8);
    let writer = write_socket(sink, rx);
    tokio::pin!(writer);
    tokio::select! {
        biased;
        result = &mut writer => result,
        result = serve_requests(stream, tx, device, log) => {
            result?;
            timeout(Duration::from_secs(1), writer).await.map_err(|_| "site drain timeout")?
        }
    }
}

async fn serve_requests(
    mut stream: impl Stream<Item = Result<Message, SocketError>> + Unpin,
    tx: mpsc::Sender<Outbound>,
    device: &Device,
    log: Log,
) -> Result<(), &'static str> {
    let mut notifications = Notifications::new(&mut device.state.borrow_mut());
    let mut changes = device.subscribe();
    let mut queue = VecDeque::<Write>::new();
    let mut active = FuturesUnordered::new();
    let mut idle = Instant::now() + IDLE;
    loop {
        if active.is_empty()
            && let Some(write) = queue.pop_front()
        {
            notifications.held.extend(
                write
                    .values
                    .keys()
                    .filter_map(|k| device.state.borrow().catalog.get(k).copied()),
            );
            active.push(write.run(device));
        }
        tokio::select! {
            Some(Completed { response, successful }) = active.next(), if !active.is_empty() => {
                enqueue(&tx, response)?;
                notifications.held.clear();
                // VideoIPath records successful sets optimistically. Publish only a
                // correction if the actual value differs from what it just recorded.
                for (p, expected) in successful {
                    if let Some(previous) = notifications.previous.get_mut(&p) { *previous = expected; }
                    device.state.borrow_mut().dirty.insert(p);
                }
            }
            message = stream.next() => {
                let message = message.ok_or("site EOF")?.map_err(|_| "site read failed")?;
                let raw = match message {
                    Message::Text(ref text) => text.as_bytes(),
                    Message::Binary(ref data) => data.as_ref(),
                    Message::Close(_) => return Err(PEER_CLOSED),
                    Message::Ping(_) => {
                        tx.try_send(Outbound::Flush).map_err(|_| "site outbound queue unavailable")?;
                        tokio::task::yield_now().await;
                        continue;
                    }
                    _ => continue,
                };
                let request = serde_json::from_slice(raw).map_err(|_| "invalid JSON")?;
                idle = Instant::now() + IDLE;
                match dispatch(request, device, &mut notifications, log)? {
                    Dispatch::Reply(reply) => enqueue(&tx, reply)?,
                    Dispatch::Set(write) if queue.len() < 4 => queue.push_back(write),
                    Dispatch::Set(write) => {
                        write.log.event(Warning, "panel.set_busy", || json!({}));
                        enqueue(&tx, frame(&write.id, "error", json!("Device write queue full; request not sent")))?;
                    }
                    Dispatch::Ignore => {}
                }
            }
            _ = changes.changed() => {}
            _ = sleep_until(idle) => return Err("backend idle timeout"),
        }
        let delta = notifications.delta(&mut device.state.borrow_mut());
        if let Some(delta) = delta {
            log.event(
                Debug,
                "videoipath.values_published",
                || json!({"count":delta["data"]["values"].as_object().map(Map::len)}),
            );
            enqueue(&tx, delta)?;
        }
        if active.is_empty()
            && queue.is_empty()
            && notifications
                .advertised
                .is_some_and(|n| n != device.state.borrow().catalog.len())
        {
            return Ok(());
        }
        // Both pumps share one local task. Give the writer a poll before another
        // iteration can queue replies from already-buffered requests.
        tokio::task::yield_now().await;
    }
}
