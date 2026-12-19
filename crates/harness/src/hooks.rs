#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookVerdict {
    Continue,
    Block(String),
}

#[derive(Clone, Debug)]
pub struct ToolEvent<'a> {
    pub session: &'a str,
    pub call: &'a str,
    pub tool: &'a str,
}

pub trait Hooks: Send + Sync {
    fn before_tool(&self, _event: &ToolEvent<'_>) -> HookVerdict {
        HookVerdict::Continue
    }

    fn on_approval_needed(&self, _event: &ToolEvent<'_>) {}

    fn on_escalation(&self, _session: &str, _reason: &str) {}
}
