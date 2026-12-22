use sysora_telemetry::Timestamp;

use crate::calendar::format_utc;
use crate::policy::Policy;
use crate::rule::{ApprovalMode, Effect, Roles, Rule, Unlisted};
use crate::window::Window;

fn roles_line(roles: &Roles) -> String {
    match roles {
        Roles::Any => "every role".to_owned(),
        Roles::Only(names) => names.iter().cloned().collect::<Vec<_>>().join(", "),
    }
}

fn approval_line(rule: &Rule) -> String {
    match rule.approval {
        ApprovalMode::Inherit => {
            "inherit, a call that changes state needs a human unless the role is autonomous and a rule says never"
                .to_owned()
        }
        ApprovalMode::Always => "always, a human approves every call".to_owned(),
        ApprovalMode::Never => {
            "never, for reversible tools below privileged, inside the windows only".to_owned()
        }
    }
}

fn rule_lines(rule: &Rule, now: Timestamp) -> Vec<String> {
    let kind = match rule.effect {
        Effect::Allow => "allow",
        Effect::Deny => "deny",
    };
    let mut lines = vec![format!("{kind} {}", rule.id)];
    lines.push(format!("  roles: {}", roles_line(&rule.roles)));
    lines.push(format!("  tool: {}", rule.tool.describe()));
    if rule.arguments.is_empty() {
        let tail = match (rule.effect, rule.unlisted) {
            (Effect::Deny, _) => "applies whatever the arguments are",
            (Effect::Allow, Unlisted::Allow) => "any arguments",
            (Effect::Allow, Unlisted::Deny) => "no arguments, any argument is refused",
        };
        lines.push(format!("  arguments: {tail}"));
    } else {
        for (name, matcher) in &rule.arguments {
            lines.push(format!("  argument {name}: {}", matcher.describe()));
        }
        if rule.effect == Effect::Allow {
            let tail = match rule.unlisted {
                Unlisted::Allow => "other arguments are allowed",
                Unlisted::Deny => "other arguments are refused",
            };
            lines.push(format!("  {tail}"));
        }
    }
    if rule.effect == Effect::Allow {
        lines.push(format!("  approval: {}", approval_line(rule)));
        lines.push(format!("  least trusted argument accepted: {}", rule.min_provenance));
        if let Some(limit) = rule.max_sensitivity {
            lines.push(format!("  data: up to {limit}"));
        }
        if let Some(rate) = &rule.rate {
            lines.push(format!("  rate: {}", rate.describe()));
        }
    }
    if !rule.windows.is_empty() {
        let windows: Vec<String> = rule.windows.iter().map(Window::describe).collect();
        lines.push(format!("  windows: {}", windows.join("; ")));
    }
    if let Some(end) = rule.expires {
        let state = if rule.is_expired(now) { " (expired)" } else { "" };
        lines.push(format!("  expires: {}{state}", format_utc(end)));
    }
    if let Some(note) = &rule.note {
        lines.push(format!("  note: {note}"));
    }
    lines
}

pub fn describe(policy: &Policy, now: Timestamp) -> Vec<String> {
    let mut lines = Vec::new();
    let Some(hash) = policy.hash() else {
        lines.push("no valid policy is in force, every request is denied".to_owned());
        return lines;
    };
    lines.push(format!("policy {hash}"));
    lines.push(format!("roles: {}", policy.roles().count()));
    for role in policy.roles() {
        lines.push(format!(
            "  {}: tools up to {}, autonomy {} ({}), data up to {}",
            role.name,
            role.ceiling,
            role.autonomy,
            role.autonomy.level(),
            role.max_sensitivity
        ));
    }
    let denies: Vec<&Rule> = policy.deny_rules().collect();
    lines.push(format!("deny rules: {}", denies.len()));
    for rule in denies {
        lines.extend(rule_lines(rule, now));
    }
    let allows: Vec<&Rule> = policy.allow_rules().collect();
    lines.push(format!("allow rules: {}", allows.len()));
    for rule in allows {
        lines.extend(rule_lines(rule, now));
    }
    lines.push("anything that no allow rule covers is denied".to_owned());
    lines
}
