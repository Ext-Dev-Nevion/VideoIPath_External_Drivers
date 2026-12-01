//! The same canonical parameter is used for metadata, reads, writes and notifications.
use crate::model::{Lock, Param, Snapshot, Table, Target};
use serde_json::{Map, Value, json};

impl Snapshot {
    pub fn value(&self, p: Param) -> Value {
        match p {
            Param::Model => json!(self.model),
            Param::Protocol => json!(self.version),
            Param::Friendly => json!(self.friendly),
            Param::HardwareId => json!(self.hardware),
            Param::TakeMode => json!(self.take),
            Param::Control(Target(Table::Inputs, i)) => json!(self.inputs[i]),
            Param::Control(Target(Table::Outputs, i)) => json!(self.outputs[i].label),
            Param::Control(Target(Table::Routes, i)) => json!(self.source(i) + 1),
            Param::Control(Target(Table::Locks, i)) => {
                json!(self.outputs[i].lock == Some(Lock::Owned))
            }
            Param::LockState(i) => json!(self.outputs[i].lock.map(Lock::label)),
            Param::SourceLabel(i) => {
                let src = self.source(i);
                json!(port_label(self.inputs[src].as_deref(), "Input", src))
            }
        }
    }

    pub fn source(&self, port: usize) -> usize {
        self.outputs[port]
            .source
            .expect("validated initial snapshot")
    }

    pub fn confirmation_value(&self, target: Target) -> Value {
        // A false lock-owned Panel value also describes a foreign lock. Only U confirms release.
        if target.0 == Table::Locks && self.outputs[target.1].lock == Some(Lock::Other) {
            return Value::Null;
        }
        self.value(Param::Control(target))
    }

    pub fn writable(&self, param: Param) -> Option<Target> {
        match param {
            Param::Control(Target(Table::Routes, i)) if self.outputs[i].lock.is_none() => None,
            Param::Control(t) => Some(t),
            _ => None,
        }
    }

    fn definition(&self, p: Param) -> Value {
        let output = |i: usize| port_label(self.outputs[i].label.as_deref(), "Output", i);
        let label = match p {
            Param::Model => "Videohub model".into(),
            Param::Protocol => "Videohub Ethernet protocol version".into(),
            Param::Friendly => "Videohub friendly name".into(),
            Param::HardwareId => "Videohub hardware unique ID".into(),
            Param::TakeMode => "Videohub Take Mode".into(),
            Param::SourceLabel(i) => format!("{} — selected input name", output(i)),
            Param::LockState(i) => format!("{} — lock status", output(i)),
            Param::Control(Target(t, i)) => match t {
                Table::Inputs => format!("Input {} label", i + 1),
                Table::Outputs => format!("Output {} label", i + 1),
                Table::Locks => format!("{} — lock from this control IP", output(i)),
                Table::Routes => format!("{} — selected input", output(i)),
            },
        };
        let kind = match p {
            Param::Control(Target(Table::Routes, _)) => {
                json!({"type":"number","range":{"from":1,"to":self.inputs.len(),"step":1,"unit":""}})
            }
            Param::TakeMode | Param::Control(Target(Table::Locks, _)) => json!({"type":"boolean"}),
            Param::LockState(_) => {
                json!({"type":"string","values":[Lock::Free.label(),Lock::Owned.label(),Lock::Other.label()]})
            }
            _ => json!({"type":"string","values":[]}),
        };
        let access = if self.writable(p).is_some() {
            json!({"type":"read_write","gpi_capable":false,"gpo_capable":false})
        } else {
            json!({"type":"read_only","gpi_capable":false})
        };
        json!({"label":label,"description":label,"type_info":kind,"value_info":access})
    }

    pub fn structure(&self) -> Value {
        let port = |direction: &str, label: Option<&str>, i| {
            json!({
                "id": format!("{direction}-{}",i+1), "label": port_label(label, if direction=="input" {"SDI Input"} else {"SDI Output"},i),
                "topology_info":{"format_type":null}
            })
        };
        let inputs: Vec<_> = self
            .inputs
            .iter()
            .enumerate()
            .map(|(i, s)| port("input", s.as_deref(), i))
            .collect();
        let outputs: Vec<_> = self
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| port("output", o.label.as_deref(), i))
            .collect();
        let definitions: Map<_, _> = self
            .catalog
            .iter()
            .map(|(id, &p)| (id.clone(), self.definition(p)))
            .collect();
        json!({"label":self.model,"product_name":self.model,"version":env!("CARGO_PKG_VERSION"),
            "modules":[{"id":"sdi","label":"SDI Router","receivers":inputs,"senders":outputs}],"dynamic_values":definitions})
    }
}

fn port_label(label: Option<&str>, fallback: &str, i: usize) -> String {
    label
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{fallback} {}", i + 1))
}

pub struct Setting {
    pub target: Target,
    pub wire: String,
    pub expected: Value,
}

impl Setting {
    pub fn validate(state: &Snapshot, id: &str, value: &Value) -> Result<Self, String> {
        let param = *state.catalog.get(id).ok_or("Unknown parameter")?;
        let target = state.writable(param).ok_or("Read-only parameter")?;
        let (wire, expected) = match target.0 {
            Table::Routes => {
                let n = value
                    .as_f64()
                    .filter(|n| n.fract() == 0. && *n >= 1. && *n <= state.inputs.len() as f64)
                    .ok_or_else(|| format!("Select an input from 1 to {}", state.inputs.len()))?
                    as usize;
                ((n - 1).to_string(), json!(n))
            }
            Table::Locks => {
                let owned = value.as_bool().ok_or("Expected a boolean lock request")?;
                (if owned { "O" } else { "U" }.into(), json!(owned))
            }
            _ => {
                let text = value
                    .as_str()
                    .filter(|s| !s.chars().any(char::is_control))
                    .ok_or("Expected a single-line label without control characters")?;
                if text.len() > 4096 {
                    return Err("Label exceeds the driver's 4096-byte limit".into());
                }
                (text.to_owned(), value.clone())
            }
        };
        Ok(Self {
            target,
            wire,
            expected,
        })
    }

    pub fn matches(&self, state: &Snapshot) -> bool {
        state.confirmation_value(self.target) == self.expected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Snapshot {
        let mut s = Snapshot::default();
        for block in [
            "PROTOCOL PREAMBLE:\nVersion: 2.8",
            "VIDEOHUB DEVICE:\nDevice present: true\nModel name: Test\nVideo inputs: 3\nVideo outputs: 2",
            "VIDEO OUTPUT ROUTING:\n0 2",
            "INPUT LABELS:\n0 Cam",
        ] {
            s.apply(block, true, |_| {}).unwrap();
        }
        s
    }
    #[test]
    fn optional_controls_require_observed_rows_and_complete_routes() {
        let mut s = fixture();
        assert!(!s.complete());
        s.apply("VIDEO OUTPUT ROUTING:\n1 0", true, |_| {}).unwrap();
        assert!(s.complete());
        let catalog = s.structure();
        assert_eq!(
            catalog["modules"][0]["receivers"][2]["label"],
            "SDI Input 3"
        );
        assert_eq!(
            catalog["dynamic_values"]["output-1-source"]["value_info"]["type"],
            "read_only"
        );
        assert_eq!(s.value(Param::SourceLabel(0)), "Input 3");
        assert!(!s.catalog.contains_key("input-3-label"));
        for block in [
            "VIDEO OUTPUT LOCKS:\n2 O",
            "VIDEO OUTPUT LOCKS:\n0 F",
            "VIDEO OUTPUT ROUTING:\n0 3",
            "CONFIGURATION:\nTake Mode: unknown",
            "END PRELUDE:",
        ] {
            assert!(s.apply(block, false, |_| {}).is_err());
        }
    }
    #[test]
    fn writes_are_strict_and_external_lock_cannot_confirm_release() {
        let mut s = fixture();
        s.apply("VIDEO OUTPUT LOCKS:\n0 L", false, |_| {}).unwrap();
        for invalid in [json!(true), json!(1.5), json!(4), json!("1")] {
            assert!(Setting::validate(&s, "output-1-source", &invalid).is_err());
        }
        assert_eq!(
            Setting::validate(&s, "output-1-source", &json!(3.0))
                .unwrap()
                .wire,
            "2"
        );
        assert!(
            !Setting::validate(&s, "output-1-lock-owned", &json!(false))
                .unwrap()
                .matches(&s)
        );
        assert!(Setting::validate(&s, "input-1-label", &json!("A\nB")).is_err());
        assert!(Setting::validate(&s, "input-1-label", &json!("界".repeat(1366))).is_err());
        assert!(Setting::validate(&s, "input-1-label", &json!("")).is_ok());
        assert!(Setting::validate(&s, "input-01-label", &json!("x")).is_err());
    }
}
