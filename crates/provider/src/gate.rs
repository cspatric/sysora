use std::fmt;

use serde::Serialize;
use sysora_secret::Redactor;
use thiserror::Error;

use crate::class::{DataClass, Sensitivity};
use crate::message::{Message, Part, Request, Role};
use crate::provider::Cleared;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    AboveCeiling,
    SecretLabel,
    KnownSecret,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AboveCeiling => "above the ceiling",
            Self::SecretLabel => "labelled secret",
            Self::KnownSecret => "contains a known secret",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "in", rename_all = "snake_case")]
pub enum Location {
    Part { message: usize, part: usize },
    Tools,
    Stop,
}

impl fmt::Display for Location {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Part { message, part } => write!(formatter, "message {message} part {part}"),
            Self::Tools => formatter.write_str("the tool definitions"),
            Self::Stop => formatter.write_str("the stop sequences"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Blocked {
    pub location: Location,
    pub label: Sensitivity,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub struct Refusal {
    class: DataClass,
    ceiling: Sensitivity,
    blocked: Vec<Blocked>,
}

impl Refusal {
    pub fn class(&self) -> DataClass {
        self.class
    }

    pub fn ceiling(&self) -> Sensitivity {
        self.ceiling
    }

    pub fn blocked(&self) -> &[Blocked] {
        &self.blocked
    }

    pub fn reasons(&self) -> Vec<Reason> {
        let mut reasons: Vec<Reason> = Vec::new();
        for blocked in &self.blocked {
            if !reasons.contains(&blocked.reason) {
                reasons.push(blocked.reason);
            }
        }
        reasons
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "refused before sending to a `{}` endpoint whose ceiling is `{}`: ",
            self.class, self.ceiling
        )?;
        for (index, blocked) in self.blocked.iter().take(5).enumerate() {
            if index > 0 {
                formatter.write_str("; ")?;
            }
            write!(
                formatter,
                "{} is `{}` and {}",
                blocked.location,
                blocked.label,
                blocked.reason.as_str()
            )?;
        }
        if self.blocked.len() > 5 {
            write!(formatter, "; and {} more", self.blocked.len() - 5)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum GateError {
    #[error("the ceiling cannot be above `restricted`: `secret` content is never sent")]
    CeilingTooHigh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate {
    class: DataClass,
    ceiling: Sensitivity,
}

impl Gate {
    pub fn new(class: DataClass, ceiling: Option<Sensitivity>) -> Result<Self, GateError> {
        let ceiling = ceiling.unwrap_or_else(|| class.default_ceiling());
        if ceiling > Sensitivity::HIGHEST_CEILING {
            return Err(GateError::CeilingTooHigh);
        }
        Ok(Self { class, ceiling })
    }

    pub fn class(&self) -> DataClass {
        self.class
    }

    pub fn ceiling(&self) -> Sensitivity {
        self.ceiling
    }

    pub fn clear<'a>(
        &self,
        request: &'a Request,
        model: &'a str,
        redactor: &Redactor,
    ) -> Result<Cleared<'a>, Refusal> {
        let blocked = self.inspect(request, redactor);
        if blocked.is_empty() {
            Ok(Cleared::new(request, model))
        } else {
            Err(Refusal { class: self.class, ceiling: self.ceiling, blocked })
        }
    }

    pub fn inspect(&self, request: &Request, redactor: &Redactor) -> Vec<Blocked> {
        let mut blocked = Vec::new();
        for (message, part, value) in request.parts() {
            let label = value.label();
            let location = Location::Part { message, part };
            if label >= Sensitivity::Secret {
                blocked.push(Blocked { location, label, reason: Reason::SecretLabel });
            } else if label > self.ceiling {
                blocked.push(Blocked { location, label, reason: Reason::AboveCeiling });
            } else if holds_known_secret(value, redactor) {
                blocked.push(Blocked { location, label, reason: Reason::KnownSecret });
            }
        }
        if !redactor.is_empty() {
            let mut tools = false;
            let mut stop = false;
            for tool in &request.tools {
                tools |= redactor.contains(&tool.name)
                    || redactor.contains(&tool.description)
                    || redactor.contains(&tool.parameters.to_string());
            }
            for text in &request.stop {
                stop |= redactor.contains(text);
            }
            for (found, location) in [(tools, Location::Tools), (stop, Location::Stop)] {
                if found {
                    blocked.push(Blocked {
                        location,
                        label: Sensitivity::Aggregate,
                        reason: Reason::KnownSecret,
                    });
                }
            }
        }
        blocked
    }

    pub fn labels(&self) -> [(Sensitivity, bool); 4] {
        let redactor = Redactor::new();
        Sensitivity::ALL.map(|label| {
            let probe = Request::new(vec![Message::new(
                Role::User,
                vec![Part::Text { text: "probe".to_owned(), label }],
            )]);
            (label, self.inspect(&probe, &redactor).is_empty())
        })
    }
}

fn holds_known_secret(part: &Part, redactor: &Redactor) -> bool {
    if redactor.is_empty() {
        return false;
    }
    let mut found = false;
    part.for_each_text(|text| found |= redactor.contains(text));
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_secret::{Redactor, Secret};

    use super::{Gate, GateError, Location, Reason};
    use crate::class::{DataClass, Sensitivity};
    use crate::message::{Message, Part, Request, Role, ToolCall, ToolSpec};

    fn labelled(label: Sensitivity) -> Request {
        Request::new(vec![Message::user("cpu is high", label)])
    }

    fn redactor_with(value: &str) -> Redactor {
        let mut redactor = Redactor::new();
        redactor.watch(&Secret::from_text(value));
        redactor
    }

    #[test]
    fn the_ceiling_defaults_to_the_class_and_can_be_lowered_or_raised_up_to_restricted() {
        assert_eq!(Gate::new(DataClass::External, None).unwrap().ceiling(), Sensitivity::Aggregate);
        assert_eq!(Gate::new(DataClass::Local, None).unwrap().ceiling(), Sensitivity::Restricted);
        let raised = Gate::new(DataClass::External, Some(Sensitivity::Identifying)).unwrap();
        assert_eq!(raised.ceiling(), Sensitivity::Identifying);
        let lowered = Gate::new(DataClass::Local, Some(Sensitivity::Aggregate)).unwrap();
        assert_eq!(lowered.ceiling(), Sensitivity::Aggregate);
        assert_eq!(
            Gate::new(DataClass::Local, Some(Sensitivity::Secret)),
            Err(GateError::CeilingTooHigh)
        );
    }

    #[test]
    fn content_above_the_ceiling_is_refused_before_it_is_cleared() {
        let gate = Gate::new(DataClass::External, None).unwrap();
        let redactor = Redactor::new();
        assert!(gate.clear(&labelled(Sensitivity::Aggregate), "m", &redactor).is_ok());
        let refusal = gate.clear(&labelled(Sensitivity::Identifying), "m", &redactor).unwrap_err();
        assert_eq!(refusal.blocked().len(), 1);
        assert_eq!(refusal.blocked()[0].reason, Reason::AboveCeiling);
        assert_eq!(refusal.blocked()[0].location, Location::Part { message: 0, part: 0 });
        assert_eq!(refusal.class(), DataClass::External);
        assert_eq!(refusal.reasons(), [Reason::AboveCeiling]);
    }

    #[test]
    fn secret_content_is_never_cleared_whatever_the_class() {
        let redactor = Redactor::new();
        for class in DataClass::ALL {
            let gate = Gate::new(class, Some(Sensitivity::Restricted)).unwrap();
            let refusal = gate.clear(&labelled(Sensitivity::Secret), "m", &redactor).unwrap_err();
            assert_eq!(refusal.blocked()[0].reason, Reason::SecretLabel, "{class}");
        }
    }

    #[test]
    fn a_known_secret_value_is_refused_in_every_place_it_can_hide() {
        let gate = Gate::new(DataClass::Local, None).unwrap();
        let redactor = redactor_with("sk-live-0123456789");
        let leaking = "token sk-live-0123456789 here";
        let call = ToolCall {
            id: "c".to_owned(),
            name: "n".to_owned(),
            arguments: json!({"key": "sk-live-0123456789"}),
            label: Sensitivity::Aggregate,
        };
        let requests = [
            Request::new(vec![Message::system(leaking)]),
            Request::new(vec![Message::user(leaking, Sensitivity::Aggregate)]),
            Request::new(vec![Message::tool_result("c", leaking, Sensitivity::Aggregate)]),
            Request::new(vec![Message::new(Role::Assistant, vec![Part::ToolCall(call)])]),
        ];
        for request in &requests {
            let refusal = gate.clear(request, "m", &redactor).unwrap_err();
            assert_eq!(refusal.blocked()[0].reason, Reason::KnownSecret);
        }
        let mut tools = Request::new(vec![Message::system("ok")]);
        tools.tools.push(ToolSpec {
            name: "n".to_owned(),
            description: leaking.to_owned(),
            parameters: json!({}),
        });
        assert_eq!(gate.inspect(&tools, &redactor)[0].location, Location::Tools);
        let mut stop = Request::new(vec![Message::system("ok")]);
        stop.stop.push("sk-live-0123456789".to_owned());
        assert_eq!(gate.inspect(&stop, &redactor)[0].location, Location::Stop);
        assert!(gate.clear(&Request::new(vec![Message::system("ok")]), "m", &redactor).is_ok());
    }

    #[test]
    fn the_refusal_names_where_and_why_but_never_what() {
        let gate = Gate::new(DataClass::External, None).unwrap();
        let request = Request::new(vec![
            Message::system("fine"),
            Message::user("payload-that-must-not-be-echoed", Sensitivity::Restricted),
        ]);
        let refusal = gate.clear(&request, "m", &Redactor::new()).unwrap_err();
        let shown = format!("{refusal} {refusal:?}");
        assert!(shown.contains("message 1 part 0"), "{shown}");
        assert!(shown.contains("restricted"), "{shown}");
        assert!(!shown.contains("payload-that-must-not-be-echoed"), "{shown}");
    }

    #[test]
    fn a_long_refusal_is_summarised() {
        let gate = Gate::new(DataClass::External, None).unwrap();
        let messages: Vec<Message> =
            (0..9).map(|_| Message::user("x", Sensitivity::Restricted)).collect();
        let refusal = gate.clear(&Request::new(messages), "m", &Redactor::new()).unwrap_err();
        assert!(refusal.to_string().ends_with("and 4 more"), "{refusal}");
    }

    #[test]
    fn the_label_table_is_measured_by_running_the_gate() {
        let external = Gate::new(DataClass::External, None).unwrap().labels();
        assert_eq!(
            external,
            [
                (Sensitivity::Aggregate, true),
                (Sensitivity::Identifying, false),
                (Sensitivity::Restricted, false),
                (Sensitivity::Secret, false),
            ]
        );
        let local = Gate::new(DataClass::Local, None).unwrap().labels();
        assert_eq!(local.map(|(_, allowed)| allowed), [true, true, true, false]);
    }

    #[test]
    fn the_gate_agrees_with_a_plain_oracle_on_random_requests() {
        let mut state = 0x1234_5678_9abc_def1_u64;
        let mut next = move |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % bound
        };
        let redactor = redactor_with("sk-live-0123456789");
        for _ in 0..2000 {
            let class = DataClass::ALL[usize::try_from(next(3)).unwrap()];
            let ceiling = match next(4) {
                0 => None,
                1 => Some(Sensitivity::Aggregate),
                2 => Some(Sensitivity::Identifying),
                _ => Some(Sensitivity::Restricted),
            };
            let gate = Gate::new(class, ceiling).unwrap();
            let allowed = ceiling.unwrap_or_else(|| class.default_ceiling());
            let count = 1 + next(4);
            let mut messages = Vec::new();
            let mut expected_ok = true;
            for _ in 0..count {
                let label = Sensitivity::ALL[usize::try_from(next(4)).unwrap()];
                let leaks = next(5) == 0;
                let text = if leaks { "has sk-live-0123456789" } else { "clean" };
                expected_ok &= label <= allowed && label != Sensitivity::Secret && !leaks;
                messages.push(Message::user(text, label));
            }
            let request = Request::new(messages);
            let outcome = gate.clear(&request, "m", &redactor);
            assert_eq!(outcome.is_ok(), expected_ok);
        }
    }
}
