use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Table {
    Routes,
    Locks,
    Inputs,
    Outputs,
}

impl Table {
    pub fn header(self) -> &'static str {
        match self {
            Self::Routes => "VIDEO OUTPUT ROUTING:",
            Self::Locks => "VIDEO OUTPUT LOCKS:",
            Self::Inputs => "INPUT LABELS:",
            Self::Outputs => "OUTPUT LABELS:",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Target(pub Table, pub usize);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    Free,
    Owned,
    Other,
}

impl Lock {
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Unlocked",
            Self::Owned => "Locked from this control IP",
            Self::Other => "Locked from another IP",
        }
    }
}

#[derive(Default)]
pub struct Output {
    pub source: Option<usize>,
    pub lock: Option<Lock>,
    pub label: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Param {
    Model,
    Protocol,
    Friendly,
    HardwareId,
    TakeMode,
    Control(Target),
    SourceLabel(usize),
    LockState(usize),
}

impl Param {
    pub fn id(self) -> String {
        match self {
            Self::Model => "device-model".into(),
            Self::Protocol => "protocol-version".into(),
            Self::Friendly => "device-friendly-name".into(),
            Self::HardwareId => "device-unique-id".into(),
            Self::TakeMode => "take-mode".into(),
            Self::SourceLabel(i) => format!("output-{}-source-label", i + 1),
            Self::LockState(i) => format!("output-{}-lock-state", i + 1),
            Self::Control(Target(t, i)) => match t {
                Table::Routes => format!("output-{}-source", i + 1),
                Table::Locks => format!("output-{}-lock-owned", i + 1),
                Table::Inputs => format!("input-{}-label", i + 1),
                Table::Outputs => format!("output-{}-label", i + 1),
            },
        }
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub version: String,
    pub model: String,
    pub friendly: String,
    pub hardware: String,
    pub take: Option<bool>,
    pub inputs: Vec<Option<String>>,
    pub outputs: Vec<Output>,
    pub catalog: HashMap<String, Param>,
    pub dirty: HashSet<Param>,
}

impl Snapshot {
    fn changed(&mut self, p: Param, new: bool) {
        if new {
            self.catalog.insert(p.id(), p);
        }
        self.dirty.insert(p);
    }

    fn row(&mut self, target: Target, text: &str) -> Result<(), &'static str> {
        let Target(table, port) = target;
        let (new, changed) = match table {
            Table::Inputs | Table::Outputs => {
                let slot = if table == Table::Inputs {
                    self.inputs.get_mut(port)
                } else {
                    self.outputs.get_mut(port).map(|o| &mut o.label)
                }
                .ok_or("invalid label port")?;
                if slot.as_deref() == Some(text) {
                    return Ok(());
                }
                let new = slot.replace(text.to_owned()).is_none();
                if table == Table::Inputs {
                    self.dirty.extend(
                        self.outputs
                            .iter()
                            .enumerate()
                            .filter(|(_, o)| o.source == Some(port))
                            .map(|(i, _)| Param::SourceLabel(i)),
                    );
                }
                (new, true)
            }
            Table::Routes => {
                let src = text
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i < self.inputs.len())
                    .ok_or("invalid source")?;
                let old = self
                    .outputs
                    .get_mut(port)
                    .ok_or("invalid routing port")?
                    .source
                    .replace(src);
                if old != Some(src) {
                    self.changed(Param::SourceLabel(port), old.is_none());
                }
                (old.is_none(), old != Some(src))
            }
            Table::Locks => {
                let lock = match text {
                    "U" => Lock::Free,
                    "O" => Lock::Owned,
                    "L" => Lock::Other,
                    _ => return Err("invalid lock"),
                };
                let old = self
                    .outputs
                    .get_mut(port)
                    .ok_or("invalid lock port")?
                    .lock
                    .replace(lock);
                if old != Some(lock) {
                    self.changed(Param::LockState(port), old.is_none());
                }
                (old.is_none(), old != Some(lock))
            }
        };
        if changed {
            self.changed(Param::Control(target), new);
        }
        Ok(())
    }

    /// The callback records fresh feedback even for rows whose values didn't change.
    pub fn apply(
        &mut self,
        block: &str,
        initializing: bool,
        mut reported: impl FnMut(Target),
    ) -> Result<(), &'static str> {
        let mut rows = block.lines();
        let header = rows.next().ok_or("empty block")?;
        if let Some(table) = [Table::Routes, Table::Locks, Table::Inputs, Table::Outputs]
            .into_iter()
            .find(|t| t.header() == header)
        {
            for row in rows {
                let (index, text) = row.split_once(' ').ok_or("malformed indexed row")?;
                let target = Target(table, index.parse().map_err(|_| "invalid index")?);
                self.row(target, text)?;
                reported(target);
            }
        } else {
            match header {
                "PROTOCOL PREAMBLE:" | "VIDEOHUB DEVICE:" | "END PRELUDE:" if !initializing => {
                    return Err("new device prelude");
                }
                "PROTOCOL PREAMBLE:" => {
                    self.version = rows
                        .find_map(|r| r.strip_prefix("Version: "))
                        .filter(|s| s.split('.').next() == Some("2"))
                        .ok_or("unsupported protocol")?
                        .into();
                    self.changed(Param::Protocol, true);
                }
                "VIDEOHUB DEVICE:" => {
                    if !self.outputs.is_empty() {
                        return Err("duplicate device block");
                    }
                    let fields: HashMap<_, _> = rows.filter_map(|r| r.split_once(": ")).collect();
                    if fields.get("Device present") != Some(&"true") {
                        return Err("device absent");
                    }
                    let count = |name| {
                        fields
                            .get(name)
                            .and_then(|v| v.parse::<usize>().ok())
                            .filter(|n| (1..=1024).contains(n))
                            .ok_or("invalid dimensions")
                    };
                    self.inputs.resize(count("Video inputs")?, None);
                    self.outputs
                        .resize_with(count("Video outputs")?, Output::default);
                    self.model = fields
                        .get("Model name")
                        .copied()
                        .filter(|s| !s.is_empty())
                        .ok_or("missing model")?
                        .into();
                    self.friendly = fields
                        .get("Friendly name")
                        .copied()
                        .unwrap_or_default()
                        .into();
                    self.hardware = fields.get("Unique ID").copied().unwrap_or_default().into();
                    self.changed(Param::Model, true);
                    if !self.friendly.is_empty() {
                        self.changed(Param::Friendly, true);
                    }
                    if !self.hardware.is_empty() {
                        self.changed(Param::HardwareId, true);
                    }
                }
                "CONFIGURATION:" => {
                    for value in rows.filter_map(|r| r.strip_prefix("Take Mode: ")) {
                        let mode: bool = value.parse().map_err(|_| "invalid Take Mode")?;
                        let old = self.take.replace(mode);
                        if old != Some(mode) {
                            self.changed(Param::TakeMode, old.is_none());
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn complete(&self) -> bool {
        !self.version.is_empty()
            && !self.model.is_empty()
            && self.outputs.iter().all(|p| p.source.is_some())
    }
}
