use std::path::{Path, PathBuf};

use super::model::{Entity, Place, Plan, Process, Step};
use crate::LabError;
use crate::definition::{FaultFile, FillPattern, GrowthPattern, Injection, NetworkEffect};

const MEMORY_FLOOR_MIB: u64 = 2048;
const MINIMUM_GROWTH_MIB: u64 = 256;
const SELF_EXPIRY_SECONDS: u64 = 30;

#[derive(Clone, Debug)]
pub struct Context {
    pub tag: String,
    pub work: PathBuf,
    pub fault_seconds: u64,
    pub run_seconds: u64,
    pub cpus: u64,
    pub memory_total_mib: u64,
    pub memory_available_mib: u64,
    pub disk_free_mib: u64,
    pub io_controller: bool,
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn lab(arguments: &[&str]) -> Vec<String> {
    strings(arguments)
}

fn unit_process(
    context: &Context,
    role: &str,
    properties: &[String],
    args: Vec<String>,
) -> Process {
    Process {
        role: format!("{}-{role}", context.tag),
        place: Place::Host,
        unit: Some(properties.to_vec()),
        args,
    }
}

fn host_process(context: &Context, role: &str, args: Vec<String>) -> Process {
    Process { role: format!("{}-{role}", context.tag), place: Place::Host, unit: None, args }
}

fn namespace_process(context: &Context, role: &str, args: Vec<String>) -> Process {
    Process { role: format!("{}-{role}", context.tag), place: Place::Namespace, unit: None, args }
}

fn ceiling(context: &Context) -> String {
    (context.run_seconds + SELF_EXPIRY_SECONDS).to_string()
}

fn with(mut args: Vec<String>, tail: &[(&str, String)]) -> Vec<String> {
    for (name, value) in tail {
        args.push(format!("--{name}"));
        args.push(value.clone());
    }
    args
}

fn memory_unit(limit: u64) -> Vec<String> {
    vec![format!("MemoryMax={limit}M"), "MemorySwapMax=0".to_owned()]
}

fn mount_steps(directory: &Path, size_mib: u32, inodes: Option<u32>) -> Vec<Step> {
    let options = match inodes {
        Some(inodes) => format!("size={size_mib}m,nr_inodes={inodes}"),
        None => format!("size={size_mib}m"),
    };
    let target = text(directory);
    vec![
        Step::Run { place: Place::Host, argv: strings(&["mkdir", "-p", &target]) },
        Step::Run {
            place: Place::Namespace,
            argv: strings(&["mount", "-t", "tmpfs", "-o", &options, "tmpfs", &target]),
        },
        Step::Run {
            place: Place::Namespace,
            argv: strings(&["touch", &text(&directory.join(".sysora-lab"))]),
        },
    ]
}

fn purge(directory: &Path) -> Step {
    Step::Lab { place: Place::Namespace, args: lab(&["purge", "--dir", &text(directory)]) }
}

fn growth_size(context: &Context, percent: u32) -> Result<(u64, u64), LabError> {
    let floor = MEMORY_FLOOR_MIB.max(context.memory_total_mib / 10);
    let wanted = context.memory_total_mib * u64::from(percent) / 100;
    let room = context.memory_available_mib.saturating_sub(floor);
    let size = wanted.min(room);
    if size < MINIMUM_GROWTH_MIB {
        return Err(LabError::Unsupported {
            fault: "memory-growth".to_owned(),
            reason: format!(
                "only {room} MiB of memory are free above the safety floor of {floor} MiB, \
                 at least {MINIMUM_GROWTH_MIB} MiB are needed"
            ),
        });
    }
    Ok((size, floor))
}

fn growth_plan(
    context: &Context,
    pattern: GrowthPattern,
    percent: u32,
    period_seconds: u32,
) -> Result<Plan, LabError> {
    let (size, floor) = growth_size(context, percent)?;
    let name = match pattern {
        GrowthPattern::Linear => "linear",
        GrowthPattern::Sawtooth => "sawtooth",
    };
    Ok(simple_unit(
        context,
        "memory",
        &memory_unit(size + 64),
        with(
            lab(&["memory-grow"]),
            &[
                ("pattern", name.to_owned()),
                ("mib", size.to_string()),
                ("period", period_seconds.to_string()),
                ("floor-mib", floor.to_string()),
                ("seconds", ceiling(context)),
            ],
        ),
    ))
}

fn cpu_plan(context: &Context, threads: u32, nice: i32, quota: Option<u32>) -> Plan {
    let mut properties = vec![format!("Nice={nice}")];
    if let Some(quota) = quota {
        properties.push(format!("CPUQuota={quota}%"));
    }
    let count = context.cpus * u64::from(threads);
    let role = format!("{}-cpu", context.tag);
    let process = unit_process(
        context,
        "cpu",
        &properties,
        with(lab(&["cpu"]), &[("threads", count.to_string()), ("seconds", ceiling(context))]),
    );
    Plan {
        onset: vec![Step::Start(process)],
        end: vec![Step::Stop(role.clone())],
        entities: vec![Entity::Role(role)],
        ..Plan::default()
    }
}

fn simple_unit(context: &Context, role: &str, properties: &[String], args: Vec<String>) -> Plan {
    let name = format!("{}-{role}", context.tag);
    Plan {
        onset: vec![Step::Start(unit_process(context, role, properties, args))],
        end: vec![Step::Stop(name.clone())],
        entities: vec![Entity::Role(name)],
        ..Plan::default()
    }
}

fn fill_plan(context: &Context, size: u32, inodes: Option<u32>, args: Vec<String>) -> Plan {
    let directory = context.work.join(format!("{}-mount", context.tag));
    let role = format!("{}-fill", context.tag);
    let mut arguments = args;
    arguments.push("--dir".to_owned());
    arguments.push(text(&directory));
    Plan {
        prepare: mount_steps(&directory, size, inodes),
        onset: vec![Step::Start(namespace_process(context, "fill", arguments))],
        end: vec![Step::Stop(role), purge(&directory)],
        entities: vec![Entity::Mount(text(&directory))],
        ..Plan::default()
    }
}

fn network_plan(context: &Context, effect: NetworkEffect) -> Plan {
    let port_file = text(&context.work.join(format!("{}-port", context.tag)));
    let report = text(&context.work.join(format!("{}-report.json", context.tag)));
    let seconds = ceiling(context);
    let device = |argv: &[&str]| Step::Run { place: Place::Namespace, argv: strings(argv) };
    let shaping: Vec<String> = match effect {
        NetworkEffect::Delay { milliseconds } => {
            strings(&["tc", "qdisc", "add", "dev", "lo", "root", "netem", "delay"])
                .into_iter()
                .chain([format!("{milliseconds}ms")])
                .collect()
        }
        NetworkEffect::Loss { percent } => {
            strings(&["tc", "qdisc", "add", "dev", "lo", "root", "netem", "loss"])
                .into_iter()
                .chain([format!("{percent}%")])
                .collect()
        }
        NetworkEffect::Bandwidth { kilobits_per_second } => {
            strings(&["tc", "qdisc", "add", "dev", "lo", "root", "tbf", "rate"])
                .into_iter()
                .chain([
                    format!("{kilobits_per_second}kbit"),
                    "burst".to_owned(),
                    "8kbit".to_owned(),
                    "latency".to_owned(),
                    "400ms".to_owned(),
                ])
                .collect()
        }
    };
    Plan {
        needs_network_namespace: true,
        prepare: vec![
            device(&["ip", "link", "set", "lo", "up"]),
            Step::Start(namespace_process(
                context,
                "serve",
                with(
                    lab(&["serve"]),
                    &[("port-file", port_file.clone()), ("seconds", seconds.clone())],
                ),
            )),
            Step::Start(namespace_process(
                context,
                "request",
                with(
                    lab(&["request"]),
                    &[
                        ("port-file", port_file),
                        ("rate", "200".to_owned()),
                        ("connections", "4".to_owned()),
                        ("seconds", seconds),
                        ("report", report),
                    ],
                ),
            )),
        ],
        onset: vec![Step::Run { place: Place::Namespace, argv: shaping }],
        end: vec![device(&["tc", "qdisc", "del", "dev", "lo", "root"])],
        entities: vec![Entity::Interface("lo".to_owned())],
    }
}

fn dependency_plan(context: &Context) -> Plan {
    let port_file = text(&context.work.join(format!("{}-port", context.tag)));
    let seconds = ceiling(context);
    let server = |context: &Context| {
        unit_process(
            context,
            "server",
            &[],
            with(
                lab(&["serve"]),
                &[("port-file", port_file.clone()), ("seconds", ceiling(context))],
            ),
        )
    };
    let client = unit_process(
        context,
        "client",
        &[],
        with(
            lab(&["request"]),
            &[
                ("port-file", port_file.clone()),
                ("rate", "100".to_owned()),
                ("connections", "2".to_owned()),
                ("seconds", seconds),
            ],
        ),
    );
    let name = format!("{}-server", context.tag);
    Plan {
        prepare: vec![Step::Start(server(context)), Step::Start(client)],
        onset: vec![Step::Stop(name.clone())],
        end: vec![Step::Start(server(context))],
        entities: vec![Entity::Role(name), Entity::Role(format!("{}-client", context.tag))],
        ..Plan::default()
    }
}

fn read_only_plan(context: &Context, size: u32) -> Plan {
    let directory = context.work.join(format!("{}-mount", context.tag));
    let target = text(&directory);
    let remount = |mode: &str| Step::Run {
        place: Place::Namespace,
        argv: strings(&["mount", "-o", &format!("remount,bind,{mode}"), &target]),
    };
    let mut prepare = mount_steps(&directory, size, None);
    prepare.push(Step::Start(namespace_process(
        context,
        "writer",
        with(lab(&["writer"]), &[("dir", target.clone()), ("seconds", ceiling(context))]),
    )));
    Plan {
        prepare,
        onset: vec![remount("ro")],
        end: vec![remount("rw")],
        entities: vec![Entity::Mount(target)],
        ..Plan::default()
    }
}

fn neighbor_plan(context: &Context, victim_threads: u32, hog_threads: u32) -> Plan {
    let pinned = vec!["CPUAffinity=0".to_owned()];
    let victim = unit_process(
        context,
        "victim",
        &pinned,
        with(
            lab(&["victim"]),
            &[("threads", victim_threads.to_string()), ("seconds", ceiling(context))],
        ),
    );
    let hog = unit_process(
        context,
        "hog",
        &pinned,
        with(lab(&["cpu"]), &[("threads", hog_threads.to_string()), ("seconds", ceiling(context))]),
    );
    let victim_role = format!("{}-victim", context.tag);
    let hog_role = format!("{}-hog", context.tag);
    Plan {
        prepare: vec![Step::Start(victim)],
        onset: vec![Step::Start(hog)],
        end: vec![Step::Stop(hog_role.clone())],
        entities: vec![Entity::Role(hog_role), Entity::Role(victim_role)],
        ..Plan::default()
    }
}

fn io_plan(
    context: &Context,
    read_mib: u32,
    readers: u32,
    write_cap_mib: u32,
) -> Result<Plan, LabError> {
    let needed = u64::from(read_mib) + u64::from(write_cap_mib) + 2048;
    if context.disk_free_mib < needed {
        return Err(LabError::Unsupported {
            fault: "io-saturation".to_owned(),
            reason: format!(
                "{} MiB are free in the work directory, {needed} MiB are needed",
                context.disk_free_mib
            ),
        });
    }
    let path = text(&context.work.join(format!("{}-io.data", context.tag)));
    Ok(simple_unit(
        context,
        "io",
        &[],
        with(
            lab(&["io"]),
            &[
                ("path", path),
                ("read-mib", read_mib.to_string()),
                ("readers", readers.to_string()),
                ("write-cap-mib", write_cap_mib.to_string()),
                ("seconds", ceiling(context)),
            ],
        ),
    ))
}

fn compute_plan(fault: &FaultFile, context: &Context) -> Option<Result<Plan, LabError>> {
    let seconds = ceiling(context);
    Some(match fault.inject {
        Injection::CpuBurn { threads_per_cpu, nice, quota_percent } => {
            Ok(cpu_plan(context, threads_per_cpu, nice, quota_percent))
        }
        Injection::MemoryGrowth { pattern, percent_of_total, period_seconds } => {
            growth_plan(context, pattern, percent_of_total, period_seconds)
        }
        Injection::MemoryPressure { limit_mib, working_set_mib } => {
            let properties = vec![
                format!("MemoryHigh={limit_mib}M"),
                format!("MemoryMax={}M", working_set_mib + 256),
                "MemorySwapMax=0".to_owned(),
            ];
            Ok(simple_unit(
                context,
                "memory",
                &properties,
                with(
                    lab(&["memory-hold"]),
                    &[("mib", working_set_mib.to_string()), ("seconds", seconds)],
                ),
            ))
        }
        Injection::MemoryThrash { limit_mib, file_mib } => {
            let path = text(&context.work.join(format!("{}-thrash.data", context.tag)));
            Ok(simple_unit(
                context,
                "memory",
                &memory_unit(u64::from(limit_mib)),
                with(
                    lab(&["file-thrash"]),
                    &[("path", path), ("mib", file_mib.to_string()), ("seconds", seconds)],
                ),
            ))
        }
        Injection::OomKill { limit_mib, allocate_mib } => Ok(simple_unit(
            context,
            "memory",
            &memory_unit(u64::from(limit_mib)),
            with(lab(&["memory-oom"]), &[("mib", allocate_mib.to_string()), ("seconds", seconds)]),
        )),
        _ => return None,
    })
}

pub fn background(context: &Context, name: &str) -> Result<Vec<Step>, LabError> {
    if name != "web-server" {
        return Err(LabError::invalid(format!("the background workload {name} is not known")));
    }
    let port_file = text(&context.work.join(format!("{}-port", context.tag)));
    let seconds = ceiling(context);
    Ok(vec![
        Step::Start(unit_process(
            context,
            "web",
            &[],
            with(
                lab(&["serve"]),
                &[("port-file", port_file.clone()), ("seconds", seconds.clone())],
            ),
        )),
        Step::Start(unit_process(
            context,
            "load",
            &[],
            with(
                lab(&["request"]),
                &[
                    ("port-file", port_file),
                    ("rate", "100".to_owned()),
                    ("connections", "2".to_owned()),
                    ("seconds", seconds),
                ],
            ),
        )),
    ])
}

pub fn plan(fault: &FaultFile, context: &Context) -> Result<Plan, LabError> {
    if let Some(planned) = compute_plan(fault, context) {
        return planned;
    }
    let fault_seconds = context.fault_seconds.to_string();
    let seconds = ceiling(context);
    match fault.inject {
        Injection::DiskFill { pattern, size_mib } => {
            let name = match pattern {
                FillPattern::Linear => "linear",
                FillPattern::Bursty => "bursty",
                FillPattern::Rotating => "rotating",
            };
            Ok(fill_plan(
                context,
                size_mib,
                None,
                with(
                    lab(&["disk-fill"]),
                    &[
                        ("pattern", name.to_owned()),
                        ("mib", size_mib.to_string()),
                        ("seconds", fault_seconds),
                    ],
                ),
            ))
        }
        Injection::InodeExhaustion { size_mib, inodes } => Ok(fill_plan(
            context,
            size_mib,
            Some(inodes),
            with(lab(&["inodes"]), &[("count", inodes.to_string()), ("seconds", fault_seconds)]),
        )),
        Injection::IoSaturation { read_mib, readers, write_cap_mib } => {
            io_plan(context, read_mib, readers, write_cap_mib)
        }
        Injection::IoLimit { .. } => {
            if context.io_controller {
                Err(LabError::Unsupported {
                    fault: fault.id.clone(),
                    reason: "the io limit is not built into this runner".to_owned(),
                })
            } else {
                Err(LabError::Unsupported {
                    fault: fault.id.clone(),
                    reason: "the io controller is not delegated to the user manager".to_owned(),
                })
            }
        }
        Injection::ReadOnlyRemount { size_mib } => Ok(read_only_plan(context, size_mib)),
        Injection::NetworkDelay { .. }
        | Injection::NetworkLoss { .. }
        | Injection::NetworkBandwidth { .. } => match fault.inject.network_effect() {
            Some(effect) => Ok(network_plan(context, effect)),
            None => Err(LabError::invalid("the injection has no network effect")),
        },
        Injection::DescriptorExhaustion { limit } => {
            let role = format!("{}-descriptors", context.tag);
            Ok(Plan {
                onset: vec![Step::Start(host_process(
                    context,
                    "descriptors",
                    with(
                        lab(&["descriptors"]),
                        &[("limit", limit.to_string()), ("seconds", seconds)],
                    ),
                ))],
                end: vec![Step::Stop(role.clone())],
                entities: vec![Entity::Role(role)],
                ..Plan::default()
            })
        }
        Injection::ProcessExhaustion { tasks_max } => Ok(simple_unit(
            context,
            "threads",
            &[format!("TasksMax={tasks_max}")],
            with(lab(&["threads"]), &[("seconds", seconds)]),
        )),
        Injection::NoisyNeighbor { victim_threads, hog_threads } => {
            Ok(neighbor_plan(context, victim_threads, hog_threads))
        }
        Injection::DependencyFailure {} => Ok(dependency_plan(context)),
        Injection::HungMount {} => Err(LabError::Unsupported {
            fault: fault.id.clone(),
            reason: "a hung mount needs a FUSE server that stops answering and the runner does \
                     not build one"
                .to_owned(),
        }),
        _ => Err(LabError::invalid("the injection is planned elsewhere")),
    }
}
