//! A device generation has one reader and one FIFO command gate for sets, queries and pings.
use crate::{
    log::{Level::*, Log},
    model::{Lock, Snapshot, Table, Target},
    panel::Setting,
    wire::Blocks,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashSet, fmt::Write as _, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::tcp::{OwnedReadHalf, OwnedWriteHalf},
    sync::{Mutex, oneshot, watch},
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_util::{codec::FramedRead, sync::CancellationToken};

type Reader = FramedRead<OwnedReadHalf, Blocks>;
type Reason = &'static str;
const ACK_WAIT: Duration = Duration::from_secs(2);
const PUSH_WAIT: Duration = Duration::from_millis(25);
const UNCONFIRMED: Reason = "Device confirmation unavailable; outcome not confirmed";
const REJECTED: Reason = "Videohub rejected the command (NAK)";
type Outcome = Result<&'static str, Reason>;

enum Feedback {
    Push {
        table: Table,
        seen: HashSet<usize>,
    },
    Dump {
        table: Table,
        acknowledged: bool,
        targets: Vec<Target>,
        observed: Option<Vec<Value>>,
    },
}

pub struct Device {
    pub state: RefCell<Snapshot>,
    writer: Mutex<OwnedWriteHalf>,
    ack: RefCell<Option<oneshot::Sender<bool>>>,
    feedback: RefCell<Option<Feedback>>,
    changes: watch::Sender<()>,
    pub retired: CancellationToken,
}

async fn block(reader: &mut Reader) -> Result<String, Reason> {
    reader
        .next()
        .await
        .ok_or("device EOF")?
        .map_err(|_| "invalid or interrupted device block")
}

impl Device {
    pub async fn open(host: &str, port: u16) -> Result<(Self, Reader), Reason> {
        let socket = crate::net::connect(host, port)
            .await
            .map_err(|_| "TCP connection failed")?;
        let (read, writer) = socket.into_split();
        let mut reader = FramedRead::new(read, Blocks::default());
        let mut state = Snapshot::default();
        timeout(Duration::from_secs(8), async {
            loop {
                let frame = block(&mut reader).await?;
                if frame.lines().next() == Some("END PRELUDE:") {
                    break;
                }
                state.apply(&frame, true, |_| {})?;
            }
            if state.complete() {
                Ok(())
            } else {
                Err("incomplete snapshot")
            }
        })
        .await
        .map_err(|_| "prelude timeout")??;
        Ok((
            Self {
                state: RefCell::new(state),
                writer: Mutex::new(writer),
                ack: RefCell::default(),
                feedback: RefCell::default(),
                changes: watch::channel(()).0,
                retired: CancellationToken::new(),
            },
            reader,
        ))
    }

    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    pub async fn monitor(&self, mut reader: Reader, log: Log) -> Result<(), Reason> {
        loop {
            let frame = block(&mut reader).await?;
            let header = frame.lines().next().unwrap_or_default();
            match header {
                "ACK" | "NAK" => {
                    if let Some(Feedback::Dump { acknowledged, .. }) =
                        &mut *self.feedback.borrow_mut()
                    {
                        *acknowledged = header == "ACK";
                    }
                    let waiter = self
                        .ack
                        .borrow_mut()
                        .take()
                        .ok_or("uncorrelated acknowledgment")?;
                    waiter
                        .send(header == "ACK")
                        .map_err(|_| "retired acknowledgment")?;
                }
                _ => {
                    let mut state = self.state.borrow_mut();
                    match &mut *self.feedback.borrow_mut() {
                        Some(Feedback::Push { table, seen }) if table.header() == header => {
                            state.apply(&frame, false, |Target(_, port)| {
                                seen.insert(port);
                            })?;
                        }
                        Some(Feedback::Dump {
                            table,
                            acknowledged: true,
                            targets,
                            observed,
                        }) if table.header() == header && observed.is_none() => {
                            let expected = if *table == Table::Inputs {
                                state.inputs.len()
                            } else {
                                state.outputs.len()
                            };
                            let mut rows = HashSet::with_capacity(expected);
                            let mut unique = true;
                            state.apply(&frame, false, |Target(_, port)| {
                                unique &= rows.insert(port);
                            })?;
                            if unique && rows.len() == expected {
                                *observed = Some(
                                    targets
                                        .iter()
                                        .map(|&target| state.confirmation_value(target))
                                        .collect(),
                                );
                            }
                        }
                        _ => state.apply(&frame, false, |_| {})?,
                    }
                    self.changes.send_replace(());
                    // Only locally recognized block names enter diagnostics.
                    if [Table::Routes, Table::Locks, Table::Inputs, Table::Outputs]
                        .iter()
                        .any(|t| t.header() == header)
                        || header == "CONFIGURATION:"
                    {
                        log.event(
                            Debug,
                            "videohub.status_block",
                            || json!({"block":header,"rows":frame.lines().count()-1}),
                        );
                    }
                }
            }
        }
    }

    async fn command(
        &self,
        writer: &mut OwnedWriteHalf,
        header: &str,
        payload: String,
        log: Log,
    ) -> Result<(), Reason> {
        if self.retired.is_cancelled() {
            return Err("Device session unavailable");
        }
        let (send, receive) = oneshot::channel();
        *self.ack.borrow_mut() = Some(send);
        // ACK has no command ID. Any cancellation from the first write through ACK retires this socket.
        let guard = self.retired.clone().drop_guard();
        let start = Instant::now();
        log.event(Debug, "videohub.command_sent", || json!({"block":header}));
        let accepted = timeout(ACK_WAIT, async {
            writer
                .write_all(payload.as_bytes())
                .await
                .map_err(|_| UNCONFIRMED)?;
            receive.await.map_err(|_| UNCONFIRMED)
        })
        .await
        .map_err(|_| UNCONFIRMED)??;
        guard.disarm();
        log.event(
            if accepted { Debug } else { Warning },
            if accepted {
                "videohub.ack"
            } else {
                "videohub.nak"
            },
            || json!({"block":header,"elapsed_ms":start.elapsed().as_millis()}),
        );
        if accepted { Ok(()) } else { Err(REJECTED) }
    }

    async fn wait_feedback(&self, duration: Duration, ready: impl Fn() -> bool) -> bool {
        let mut changes = self.subscribe();
        timeout(duration, async {
            while !ready() {
                changes.changed().await.expect("device owns sender");
            }
        })
        .await
        .is_ok()
    }

    pub async fn set(
        &self,
        table: Table,
        settings: &[Setting],
        deadline: Instant,
        log: Log,
    ) -> Vec<Outcome> {
        const EXPIRED: Reason = "Request deadline reached; command not sent";
        let Ok(mut writer) = timeout_at(deadline, self.writer.lock()).await else {
            return vec![Err(EXPIRED); settings.len()];
        };
        if Instant::now() >= deadline {
            return vec![Err(EXPIRED); settings.len()];
        }
        if self.retired.is_cancelled() {
            return vec![Err("Device session unavailable"); settings.len()];
        }
        let header = table.header();
        let mut payload = format!("{header}\n");
        let mut pending = Vec::new();
        let mut outcomes = Vec::with_capacity(settings.len());
        {
            let state = self.state.borrow();
            for (index, setting) in settings.iter().enumerate() {
                let Target(_, port) = setting.target;
                if matches!(table, Table::Routes | Table::Locks)
                    && !matches!(state.outputs[port].lock, Some(Lock::Free | Lock::Owned))
                {
                    outcomes.push(Err("Output lock is unknown or held by another control IP"));
                } else if setting.matches(&state) {
                    outcomes.push(Ok("already_satisfied"));
                } else {
                    writeln!(payload, "{port} {}", setting.wire).expect("write to String");
                    pending.push((index, setting));
                    outcomes.push(Err(UNCONFIRMED));
                }
            }
        }
        if pending.is_empty() {
            return outcomes;
        }
        payload.push('\n');
        *self.feedback.borrow_mut() = Some(Feedback::Push {
            table,
            seen: HashSet::new(),
        });
        let confirm = async {
            self.command(&mut writer, header, payload, log).await?;
            // Cancellation after ACK but before trustworthy readback is also ambiguous.
            let guard = self.retired.clone().drop_guard();
            let all_reported = self
                .wait_feedback(PUSH_WAIT, || {
                    matches!(&*self.feedback.borrow(), Some(Feedback::Push { seen, .. })
                    if pending.iter().all(|(_, setting)| seen.contains(&setting.target.1)))
                })
                .await;
            if !all_reported
                || !pending
                    .iter()
                    .all(|(_, setting)| setting.matches(&self.state.borrow()))
            {
                *self.feedback.borrow_mut() = Some(Feedback::Dump {
                    table,
                    acknowledged: false,
                    targets: pending.iter().map(|(_, setting)| setting.target).collect(),
                    observed: None,
                });
                log.event(
                    Debug,
                    "videohub.readback_requested",
                    || json!({"block":header,"targets":pending.len()}),
                );
                match self
                    .command(&mut writer, header, format!("{header}\n\n"), log)
                    .await
                {
                    Ok(()) => {}
                    Err(REJECTED) => {
                        guard.disarm(); // The query was rejected; no dump is outstanding.
                        return Err(
                            "Write acknowledged; readback rejected and outcome not confirmed",
                        );
                    }
                    Err(reason) => return Err(reason),
                }
                if !self
                    .wait_feedback(ACK_WAIT, || {
                        matches!(
                            &*self.feedback.borrow(),
                            Some(Feedback::Dump {
                                observed: Some(_),
                                ..
                            })
                        )
                    })
                    .await
                {
                    return Err(UNCONFIRMED);
                }
            }
            guard.disarm();
            Ok(())
        };
        let result = timeout_at(deadline, confirm)
            .await
            .unwrap_or(Err(UNCONFIRMED));
        let feedback = self.feedback.borrow_mut().take();
        let dump = match feedback {
            Some(Feedback::Dump { observed, .. }) => observed,
            _ => None,
        };
        let state = self.state.borrow();
        for (row, (index, setting)) in pending.into_iter().enumerate() {
            outcomes[index] = result.and_then(|()| {
                let matched = match &dump {
                    Some(observed) => observed[row] == setting.expected,
                    None => setting.matches(&state),
                };
                if matched {
                    Ok("confirmed")
                } else {
                    Err("Videohub readback differs from request")
                }
            });
        }
        outcomes
    }

    pub async fn heartbeat(&self, log: Log) -> Result<(), Reason> {
        loop {
            sleep(Duration::from_secs(10)).await;
            let mut writer = self.writer.lock().await;
            self.command(&mut writer, "PING:", "PING:\n\n".into(), log)
                .await?;
        }
    }
}
