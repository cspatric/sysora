# 0022. A governor, cost classes and a schedule for each source

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The v0.1 agent runs every collector in every round, whatever it costs, and nothing degrades an agent that spends more than its budget. The envelope is 1% of one core and 100 MiB without models ([Resource budgets](../budgets.md)). What guards it is the limits in the code and the ceilings of the supervisor: a unit with `MemoryMax=256M` and a DaemonSet with a limit of 256Mi, which kill the agent and tell nobody why. The agent measured itself only as numbers (`agent.cpu_percent`, `agent.memory_rss_bytes`) that a rule with a fixed threshold could watch.

The sources are not equal. A read of `/proc/meminfo` takes microseconds, a walk of the cgroup tree or a `statvfs` on a network mount takes milliseconds and can block, and per-process memory detail from `smaps_rollup` is two hundred times dearer per process than `stat`. Hosts have 2 GB to 4 GB, so a fixed 10 s schedule for everything is either too slow for the cheap signals or too heavy for the dear ones, and the agent cannot shed load in the right order.

Facts that bear on the choice:

- The agent is local first and read-only. Degrading means reading less, never doing something else.
- A host in trouble is the one that most needs data, so the cheap essential signals must be the last to go.
- The collectors read files through `HostPaths`, so everything the agent measures about itself can be tested with fixtures if it is read the same way.
- A level change that nobody can see is a silent failure, which the project does not accept.

## Decision

We will give every collector a cost class, every source a schedule of its own, and the agent a governor that moves it between four levels.

- **Cost classes.** Every collector kind declares one of C0 to C3, by the cost of one read: C0 under 50 µs, C1 under 1 ms, C2 under 10 ms, C3 anything dearer or anything that takes a kernel lock. C0 is essential and C2 and C3 are optional. No built-in collector is C3 yet.
- **Schedules.** A source runs every `n` rounds, where `n` is its multiple of `agent.interval`, between a floor and a ceiling that come from its class or from its own entry in `[schedule.collectors]`. With no `[schedule]` table every source runs in every round, which is the schedule of v0.1, and a regression test compares the series of the default configuration with the ones of an agent without a governor. The default ceilings are 1, 2, 4 and 8 for C0 to C3, so the essential signals cannot be slowed unless the operator raises their ceiling.
- **Levels.** Normal, Conserve, Minimal and Safe. Conserve stretches C2 sources to two and C3 sources to four times their multiple. Minimal pauses C2 and C3, stretches C1 to two, stops the model observers and suspends the long-horizon tiers. Safe pauses everything but C0. A multiple never leaves the ceiling of its source.
- **Measurement.** The governor reads the agent's own CPU time from `/proc/self/stat`, its resident size from `/proc/self/statm`, the duration of the round and the fill of the fullest sink queue, once per round, through `HostPaths`. Rounds are grouped into windows of `budget.window`, and one verdict per window decides: calm, steady, warm, over or hard. Three warm windows degrade to Conserve, three over windows degrade Conserve to Minimal, and one hard window (150% of a budget) goes to Safe at once. A level is left one step at a time after three calm windows, and a relapse within ten windows doubles the calm windows that the next recovery needs, up to eight times.
- **Exit.** In Safe, memory at the hard cap for three windows makes `Agent::run` return `Exit::Governor` with the reason, which the status file records and the command line turns into a failing exit, so that the supervisor restarts the agent. The unit restarts on failure and the DaemonSet restarts the container.
- **Visibility.** Every change is logged, becomes a finding of the observer `governor` (rule and subject `agent.governor_level`, domain `agent`, severity by level) that the incident tracker groups, and moves the series `agent.governor_level` and `agent.governor_transitions_total`. A paused source is named in the collection report, in the `schedule` section of the status file and in `agent.sources_paused`, with who paused it and why. A reading the agent cannot take, because `/proc/self` is unreadable, is absent and never zero: the governor then runs on the round duration and the queues.
- **On by default.** `budget.governor` is true, with the envelope as the budgets. An operator who does not want it sets it to false, and the agent then measures itself and reports, and never changes level.

The governor is a pure state machine that takes readings and returns changes. The agent applies a change through the planner, which sets the plan of each source and tells the store the period of each owner, and through the observer pipeline, which pauses the models.

## Alternatives considered

- **Leave degradation to the supervisor** — systemd and Kubernetes kill the process when it passes a limit. They cannot slow a source, they say nothing about why, and a restart loses the history in memory.
- **One cadence knob for everything** — a longer `agent.interval` slows the essential signals as much as the dear ones, and it changes the interval of every rate and every window. A multiple for each source keeps the round and the rates as they are.
- **Measure CPU with `getrusage`** — it needs no file, but a fixture cannot drive it, so no test could show the governor moving. `/proc/self` through `HostPaths` costs about a file read a round and lets the tests set any CPU and memory they like.
- **Off by default** — it would keep the behavior of v0.1 exactly, but the budgets would again describe nothing. The governor changes nothing while the agent is inside 80% of its budgets, and the regression test shows that the sources and the series of the default configuration are the same with the governor on and off while the agent stays inside them.
- **A hard exit without levels** — the supervisor's answer, with no steps between a healthy agent and a dead one.

## Consequences

- **Positive:** the agent degrades in an order that keeps the signals a host in trouble needs, every step is observable, and recovery has hysteresis so a load at the edge of a budget does not flap. Budgets and the order of degradation are in one place, the planner and the governor, and the rest of the agent only asks the level what it allows.
- **Negative:** the measurement is of the whole process, so a thread of a library counts too. CPU comes from clock ticks of 10 ms, so a window needs enough rounds to be meaningful: a window has at least three rounds. The governor is on by default, so an agent that runs hot now slows its optional sources, and an operator who wants v0.1 exactly sets `budget.governor = false`. A replay runs with the governor off and the default schedule, because a trace has no collectors: it does not simulate a schedule.
- **Seams for the milestones that follow:** `CollectorSet::request` and `Agent::request_collection` make one source run in the next round, whatever its period, which is the entry for an event-driven trigger. `Level::allows_tools` and `Level::allows_investigations` say what the agent runtime and the investigations may start at each level, and neither of those exists yet, so the answers have no effect today. The governor does not yet look at the host's own pressure to shed the sources that are heavy for the host first.
- **Follow-ups:** the shares per layer and the thresholds are still targets until [experiment E1](../research-plan.md#e1-overhead-and-budget-enforcement) runs on the reference hosts. The adaptive cadence is not built, and it needs the faults of the Lab to be justified by [experiment E3](../research-plan.md).
