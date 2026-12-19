# 0024. Reload the configuration on SIGHUP and keep the last good one

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The agent reads its configuration once, at start. Changing a threshold, a schedule, a budget or a sink means a restart, which loses the history in memory, every open finding and the state of the detectors, on the host that is most likely to be in trouble. [ADR 0009](0009-toml-configuration.md) left reload open, and [ADR 0020](0020-process-control-through-the-status-file.md) already gives the command line a way to find the agent: the `pid` in its status file.

Until now the agent did not handle `SIGHUP`, so the signal that every service manager uses for a reload ended it. A reload that goes wrong must not do the same: an operator who saves a file with a typo cannot be allowed to stop the observer that is watching the host.

Facts that bear on the choice:

- The configuration is strict TOML and is validated as a whole, so a file can be refused before anything changes.
- Some tables are read once into structures that outlive a round: the series store, the collectors, the status file and the recorder. Swapping them means losing or re-opening what they hold.
- Sinks, observers, the model pack, the schedule and the budget are rebuilt from the configuration in a round or less.
- Observers and sinks that an embedding program adds do not come from the file and must not be lost.
- A counter that goes back after a reload is a false signal.

## Decision

We will reload on `SIGHUP`, apply the tables that can change while the agent runs, and keep the previous configuration whenever the new one is not usable.

- **Trigger.** `Shutdown::listen` turns `SIGHUP` into a reload request, and `Shutdown::wait_event` returns `Wake::Stop`, `Wake::Reload` or `Wake::Timeout`, so the loop serves a reload between two rounds. A stop wins over a reload and requests that arrive together count as one. `AgentBuilder::reloader` takes the function that reads the configuration again, and `Agent::reload` takes a configuration directly, which is what the tests and an embedding program use. The command line gives the reloader the same loader that `sysora run` used.
- **All or nothing.** The configuration is validated first. Then the new observers, the model pack and the sinks are built next to the running ones. The only step that can still fail is starting the sink threads, and it runs before anything else changes. Only then are the pieces swapped. A reload that fails leaves the agent as it was.
- **What applies.** `schedule`, `budget`, `flow`, `sinks`, `observers` and `models`. `agent`, `paths`, `store`, `collectors`, `status`, `recorder` and `logging` need a restart: a reload lists them in `restart_required` and the running values stay. A test checks that every table of the configuration is in exactly one of the two lists, so a new table cannot be forgotten.
- **The model pack is read at every reload.** The digests are checked again even when `models` did not change, so a pack replaced on disk is picked up. If only the pack changed, only the model observers are replaced and the statistical observers keep what they have learned. A pack that is missing or invalid, or a model that runs now and would be rejected, rejects the reload, so a reload never trades a model that verifies for one that does not. Disabling models in the file is the way to remove them.
- **Replaced pieces leave nothing open.** The findings that replaced observers held open are cleared once, with the reason `the configuration was reloaded` or `the model pack was reloaded`, so a finding never outlives the rule that raised it. Observers and sinks added by the embedding program are kept with their state. The sinks that come from the file are drained, up to `flow.flush_timeout`, before they are closed.
- **Counters do not go back.** The counters of retired sinks and observers (errors, drops, deliveries, observer faults, inferences of a model) are carried over by label, so `agent.sink_errors_total`, `agent.sink_dropped_total`, `agent.observer_faults_total` and `agent.model_inferences_total` stay monotonic.
- **A rejection is visible.** It is logged at `warn`, counted in `agent.reload_failures_total`, recorded in the `reload` section of the status file with its reason, and raised as the finding `agent.reload_failed` (observer `reload`, warning), which is updated by repeated failures and cleared by the next reload that is not rejected.
- **The command.** `sysora reload` finds the agent through the status file as `stop` does, refuses unless the process is verified to be the agent, sends `SIGHUP`, waits for the status file to report a newer attempt and prints what was applied, what needs a restart or why it was rejected. It exits 0 for an applied or unchanged reload and 1 for a rejection or a timeout. The systemd unit has `ExecReload=/bin/kill -HUP $MAINPID`.
- **The governor stays where it is.** A reload that changes the budget starts a new window and keeps the level. A reload that changes the schedule plans again for the level that is current.

## Alternatives considered

- **Restart on every change** — what happens today, and it loses the history and the open findings. It stays the answer for the tables that need it.
- **Watch the file and reload by itself** — it avoids a signal, but a half-written file or an editor that saves in two steps would be read. A signal is an explicit act, and `sysora config check` can be run first.
- **Apply what is valid and skip what is not** — the agent would run on a configuration that no file describes. One reason to reject is easier to explain than a partial result.
- **Reload `store` and `collectors` too** — the store holds the history that a reload is meant to keep, and the collectors hold counters their rates depend on. Replacing them would break the first round after a reload for every rate. They need a restart, and the reload says so.
- **Rebuild every observer on any change** — simpler, but a new pack would make the detectors learn again. Replacing only the model observers when only the pack changed costs a few lines.

## Consequences

- **Positive:** a threshold, a schedule, a budget, a sink or a pack can change without losing the history, and a bad file cannot stop the agent. Every attempt is visible in the log, the status file, a series and a finding. The command line, systemd and `kill -HUP` give the same behavior.
- **Negative:** a change to the `observers` table makes the statistical observers learn again, so for a few windows they may say less. The queue size and drop policy of a sink that an embedding program added stay what they were until restart. A reload reads and hashes the model pack each time, which is bounded by the size of the pack.
- **Follow-ups:** `store` and `collectors` could be made reloadable one key at a time if a need appears. `ExecReload` and the commands for Docker and Kubernetes are documented but were not run against a real systemd, Docker or cluster. The Kubernetes rollout stays the supported way to change the configuration there.
