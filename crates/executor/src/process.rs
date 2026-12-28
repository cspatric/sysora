use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde_json::Value;
use sysora_tool::{ObjectSchema, RiskClass, Schema};

use crate::action::{Action, ActionInfo, Change, Plan, Restoration, Restored, Verification};
use crate::error::ActionError;
use crate::roots::{CgroupPath, Roots, read_file};

pub const MAX_PID: i64 = 4_194_304;
pub const MAX_WAIT_MS: i64 = 10_000;
pub const DEFAULT_WAIT_MS: u64 = 2_000;
const POLL: Duration = Duration::from_millis(20);
const STAT_START_TIME_INDEX: usize = 19;

#[derive(Debug)]
pub struct Terminate {
    info: ActionInfo,
}

impl Terminate {
    pub fn new() -> Self {
        Self {
            info: ActionInfo {
                name: "process.terminate",
                summary: "Sends SIGTERM to one process named by its cgroup and start time. It cannot be undone.",
                risk: RiskClass::Privileged,
                reversible: false,
                parameters: ObjectSchema::new()
                    .required("cgroup", Schema::text(256), "the cgroup path the process must be in")
                    .required("pid", Schema::integer(Some(2), Some(MAX_PID)), "the process id")
                    .required(
                        "start_time",
                        Schema::integer(Some(1), None),
                        "field 22 of /proc/<pid>/stat, in clock ticks since boot",
                    )
                    .optional(
                        "wait_ms",
                        Schema::integer(Some(0), Some(MAX_WAIT_MS)),
                        "how long to wait for the process to end, 2000 when absent",
                    ),
            },
        }
    }
}

impl Default for Terminate {
    fn default() -> Self {
        Self::new()
    }
}

struct Wanted {
    pid: i32,
    start_time: u64,
    cgroup: CgroupPath,
    wait: Duration,
}

fn wanted(params: &Value) -> Result<Wanted, ActionError> {
    let pid = params["pid"]
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| ActionError::Parameters("pid is missing".to_owned()))?;
    let start_time = params["start_time"]
        .as_u64()
        .ok_or_else(|| ActionError::Parameters("start_time is missing".to_owned()))?;
    let cgroup = CgroupPath::parse(params["cgroup"].as_str().unwrap_or(""))?;
    let wait = Duration::from_millis(params["wait_ms"].as_u64().unwrap_or(DEFAULT_WAIT_MS));
    Ok(Wanted { pid, start_time, cgroup, wait })
}

#[derive(Debug, PartialEq, Eq)]
struct Stat {
    state: char,
    parent: i64,
    start_time: u64,
}

fn parse_stat(text: &str) -> Option<Stat> {
    let (_, rest) = text.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some(Stat {
        state: fields.first()?.chars().next()?,
        parent: fields.get(1)?.parse().ok()?,
        start_time: fields.get(STAT_START_TIME_INDEX)?.parse().ok()?,
    })
}

fn read_stat(roots: &Roots, pid: i32) -> Result<Stat, ActionError> {
    let text = read_file(&roots.proc.join(pid.to_string()).join("stat"))
        .map_err(|_| ActionError::Identity("the process does not exist".to_owned()))?;
    parse_stat(&text)
        .ok_or_else(|| ActionError::Host("the stat of the process is unreadable".to_owned()))
}

fn read_cgroup(roots: &Roots, pid: i32) -> Result<String, ActionError> {
    let text = read_file(&roots.proc.join(pid.to_string()).join("cgroup"))
        .map_err(|_| ActionError::Identity("the process does not exist".to_owned()))?;
    text.lines().find_map(|line| line.strip_prefix("0::")).map(str::to_owned).ok_or_else(|| {
        ActionError::Unsupported("the host does not expose a cgroup v2 path".to_owned())
    })
}

fn check_identity(wanted: &Wanted, roots: &Roots) -> Result<Stat, ActionError> {
    let own = i64::from(std::process::id());
    if i64::from(wanted.pid) == own || wanted.pid <= 2 {
        return Err(ActionError::Identity("this process may not be terminated".to_owned()));
    }
    let stat = read_stat(roots, wanted.pid)?;
    if stat.parent == 2 {
        return Err(ActionError::Identity("kernel threads may not be terminated".to_owned()));
    }
    if stat.start_time != wanted.start_time {
        return Err(ActionError::Identity(
            "the start time differs: the pid belongs to another process now".to_owned(),
        ));
    }
    let cgroup = read_cgroup(roots, wanted.pid)?;
    if cgroup != format!("/{}", wanted.cgroup.as_str()) {
        return Err(ActionError::Identity("the process is not in the named cgroup".to_owned()));
    }
    if matches!(stat.state, 'Z' | 'X') {
        return Err(ActionError::Identity("the process has already ended".to_owned()));
    }
    Ok(stat)
}

impl Action for Terminate {
    fn info(&self) -> &ActionInfo {
        &self.info
    }

    fn normalize(&self, params: &Value) -> Value {
        let mut complete = params.clone();
        if let Some(object) = complete.as_object_mut() {
            object.entry("wait_ms").or_insert_with(|| Value::from(DEFAULT_WAIT_MS));
        }
        complete
    }

    fn plan(&self, params: &Value, roots: &Roots) -> Result<Plan, ActionError> {
        let wanted = wanted(params)?;
        let stat = check_identity(&wanted, roots)?;
        Ok(Plan {
            changes: vec![Change {
                target: format!("process {}", wanted.pid),
                before: format!("running, state {}", stat.state),
                after: "SIGTERM sent".to_owned(),
            }],
            notes: vec!["the signal cannot be undone".to_owned()],
            previous: Value::Null,
        })
    }

    fn apply(&self, _plan: &Plan, params: &Value, roots: &Roots) -> Result<(), ActionError> {
        let wanted = wanted(params)?;
        check_identity(&wanted, roots)?;
        let pid = Pid::from_raw(wanted.pid)
            .ok_or_else(|| ActionError::Parameters("the pid is not valid".to_owned()))?;
        let descriptor = pidfd_open(pid, PidfdFlags::empty())
            .map_err(|error| ActionError::Host(format!("pidfd_open failed: {error}")))?;
        check_identity(&wanted, roots)?;
        pidfd_send_signal(&descriptor, Signal::TERM)
            .map_err(|error| ActionError::Host(format!("the signal failed: {error}")))
    }

    fn verify(
        &self,
        _plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Verification, ActionError> {
        let wanted = wanted(params)?;
        let started = Instant::now();
        loop {
            let ended = match read_stat(roots, wanted.pid) {
                Err(_) => true,
                Ok(stat) => matches!(stat.state, 'Z' | 'X') || stat.start_time != wanted.start_time,
            };
            if ended {
                return Ok(Verification {
                    verified: true,
                    detail: format!("process {} has ended", wanted.pid),
                });
            }
            if started.elapsed() >= wanted.wait {
                return Ok(Verification {
                    verified: false,
                    detail: format!(
                        "process {} was still running after {} ms",
                        wanted.pid,
                        wanted.wait.as_millis()
                    ),
                });
            }
            thread::sleep(POLL);
        }
    }

    fn rollback(
        &self,
        _plan: &Plan,
        _params: &Value,
        _roots: &Roots,
    ) -> Result<Restoration, ActionError> {
        Ok(Restoration {
            restored: Restored::No,
            detail: "a terminated process cannot be brought back".to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::parse_stat;

    #[test]
    fn the_stat_of_a_process_with_awkward_name_parses() {
        let text = "123 (a) b (c)) S 1 123 123 0 -1 4194560 100 0 0 0 1 1 0 0 20 0 1 0 987654 1 1 18446744073709551615";
        let stat = parse_stat(text).unwrap();
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.parent, 1);
        assert_eq!(stat.start_time, 987_654);
    }

    #[test]
    fn a_short_or_broken_stat_is_refused() {
        assert!(parse_stat("1 (x) S 1").is_none());
        assert!(parse_stat("no parenthesis").is_none());
        assert!(parse_stat("").is_none());
    }
}
