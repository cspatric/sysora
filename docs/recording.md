# Recording and replay

The recorder writes the input of the analysis of each round to a file. `sysora replay` feeds that file through the same observers again and prints what they would have reported. Every later claim in the [research plan](research-plan.md), about a detector, a baseline or a model, has to be checked on data that someone can run again, and this is where that data comes from. This page describes what exists. It is [experiment E0](research-plan.md#e0-recorder-replay-and-baselines) with its first part built.

## What a trace holds

A trace holds, for each round, the samples that the collectors and the agent's own vitals put into the series store, and the series interruptions that the collectors reported, such as a counter that reset. The samples include the agent's own `agent.*` series, because those are inputs to the rules too. The `model.score` series that the model observers publish also goes into the store, but it is not recorded: a replay computes it again from the samples.

It does not hold the records. Sinks write those, and a replay produces them again. It does not hold the raw files of `/proc` either, so a replay cannot test a change to a collector. It tests everything after the collectors: the rules, the detectors, the incident grouping and the model pack.

A trace has no entity events yet, because the agent does not collect any.

## Turning it on

The recorder is off by default. Add a `recorder` table to `sysora.toml`:

```toml
[recorder]
enabled = true
path = "/var/lib/sysora/trace.jsonl"
max_bytes = 67108864
keep = 3
```

The keys are in the [configuration reference](configuration.md#recorder). Every run starts a new file, and the file of the previous run is rotated to `trace.jsonl.1`. `sysora status` shows the rounds written, the size and the errors.

A recorder that cannot write is counted, logged once and retried on the next round. It never stops the agent.

### What it costs

| What | Measured | Conditions |
| --- | --- | --- |
| Time to encode and write one round | 23 microseconds | 150 series, release build, a development machine. At the default interval of 10 seconds that is 0.0002% of one core |
| Size of one round | 2.2 kilobytes in a real run, 2.8 in the synthetic one | 130 series on a real host, 150 on the synthetic one |
| Size per day at the default interval | about 19 megabytes | 8640 rounds at 2.2 kilobytes. The default limits keep up to 256 megabytes, which is between 10 and 14 days, depending on how full the current file is |

Two runs of the agent for 60 rounds at a one second interval, one with the recorder and one without, used 0.22 and 0.20 CPU seconds and a peak of 5.8 and 5.9 MiB of resident memory. The clock ticks in hundredths of a second and the runs are short, so read that as "no difference that this measurement can see". The target of 0.1% of one core and 4 MiB is therefore met on time, with a wide margin, and has not been checked on memory with a measurement that could show a few hundred kilobytes.

The timing check is an ignored test: `cargo test --release -p sysora-agent --test recorder_cost -- --ignored --nocapture`.

### Privacy

A trace holds the label values of every series: mount points, device names, network interfaces, cgroup paths and the resource attributes of the host, which include its name. Treat a trace like a log. Review it before you share it.

## Replaying

```text
sysora replay /var/lib/sysora/trace.jsonl
```

The command builds an agent from the configuration, feeds it every round of the trace and prints the findings and the incident events. The output looks like this:

```text
TIME                  RECORD    PHASE   SEVERITY  DOMAIN   WHAT                     SUMMARY
2026-12-14 13:31:34Z  finding   raised  critical  storage  storage.filesystem_full  Filesystem is nearly full: fs.used_percent{device="/dev/sda1",fstype="ext4",mount="/data"} is 99.69 (above 95)
2026-12-14 13:31:34Z  incident  opened  critical  storage  storage-1797255094909    1 active findings

replayed 61 rounds from 2026-12-14 13:31:32Z to 2026-12-14 13:32:32Z
1 findings, 1 incident events, 0 series interruptions
```

With `--format json` the records go to stdout as the JSON lines that a sink writes, and the summary goes to stderr, so the output can be piped.

- **The configuration decides what is detected.** Replay the same trace under a different rule set, thresholds or model pack to compare them. The default rules of a newer version can give a different answer on an old trace, and that is the point.
- **The trace decides the rest.** The replay takes the boot identifier, the start time, the resource and the interval from the trace header. It uses that interval, because a freshness bound of one and a half intervals means something else at 60 seconds than at one.
- **The configuration is validated with the interval of the trace.** The replay sets `agent.interval` to the interval in the header and then validates the configuration, so `store.stale_after` must be at least three times that interval. `sysora config check` cannot know the interval of a trace. A trace recorded at an interval of 5 minutes does not replay under the default `store.stale_after` of 10 minutes: the command exits 1 with `store.stale_after must be at least three times agent.interval`. Raise `store.stale_after` in the file that you give to `--config`.
- **The metrics of the host are not read.** A replay runs no collector and opens no metric file. It still detects the environment, as a live agent does, from a few local files and environment variables, and the result does not enter its output, because the resource comes from the trace. It loads the model pack from `models.dir` when `models.enabled` is true, so the pack on the machine that replays takes part in the analysis. It writes no configured sink, no status file and no trace, so it is safe on the machine that is recording.

`sysora trace FILE` prints the header and counts the rounds, series, values and interruptions of a trace, and tells you if the file ends in a torn line:

```text
trace          trace.jsonl
schema         1
written by     sysora 0.1.0-dev
run            1a274c05aad-1eedf-0, started 2026-12-14 13:31:32Z
interval       1s
rounds         61 from 2026-12-14 13:31:32Z to 2026-12-14 13:32:32Z
series         130
values         7736
interruptions  0
resource       host.name = node-1
resource       service.name = sysora-agent
resource       service.version = 0.1.0-dev
```

From Rust, `sysora_agent::replay(config, reader, sink)` does the same, and `Agent::replay` feeds one round at a time.

### What is guaranteed

A trace replayed under the configuration it was recorded with gives the records that the live agent produced: the same findings, the same incidents, the same boot identifier and the same sequence numbers. Replaying a trace three times gives byte-identical output. Both are tests: `replaying_a_recorded_run_reproduces_its_records_exactly` and `replaying_three_times_gives_byte_identical_output` in `crates/agent/tests/recording.rs`.

The guarantee holds because the analysis depends only on the samples, the times and the configuration. It would break if an observer read the clock or a random source, and the tests are what would catch that.

## The format

A trace is JSON lines. There are three kinds of line, told apart by the `trace` field.

```json
{"trace":"header","schema":1,"version":"0.1.0-dev","boot_id":"1a274c05aad-1eedf-0","started_at":1797255092910,"interval_ms":1000,"resource":{"host.name":"node-1","service.name":"sysora-agent","service.version":"0.1.0-dev"}}
{"trace":"series","id":0,"metric":"mem.used_percent","unit":"percent","kind":"gauge","labels":{}}
{"trace":"series","id":1,"metric":"fs.used_percent","unit":"percent","kind":"gauge","labels":{"device":"/dev/sda1","fstype":"ext4","mount":"/"}}
{"trace":"tick","at":1797255092910,"values":[[0,41.5],[1,97.35]]}
{"trace":"tick","at":1797255093910,"values":[[0,41.6],[1,97.35]],"interruptions":[{"metric":"net.rx_bytes_per_second","labels":{"interface":"eth0"},"reason":"counter_reset"}]}
```

- **Header.** The first line of every file: the schema version, the version of the agent, the boot identifier, the start time in Unix milliseconds, the interval in milliseconds and the resource.
- **Series.** Declares a series once and gives it a number. A tick refers to series by number. This is what keeps a round at about two kilobytes: without it, each value would repeat the name, the unit and the labels. A series that first appears later is declared just before the tick that uses it.
- **Tick.** One per round. `at` is the time of the round in Unix milliseconds, and every value in it carries that time. `values` is a list of `[series, value]` pairs. `interruptions` is present only when the round had some, and names the series by metric and labels because an interrupted series may have no value in that round.

A few rules hold the format together:

- A file is a **segment**: the rounds of one run, starting with a header. When a file would pass `max_bytes`, the writer rotates it and starts the next one with a new header and fresh series declarations, so any file can be replayed on its own, from an empty store. A new run always starts a new file.
- A value that is not finite is not written. The count of skipped values is in the status. The store would have refused it too.
- A dictionary of more than 65,536 series is declared again from number 0. A reader treats a series line with a known number as a redefinition.
- Floating point values are written in their shortest exact form, so a value reads back as the same 64 bits.
- A reader refuses a schema it does not know, an undeclared series number and a second header in one file, and names the line of a damaged record. It accepts a last line that was cut short, which is what a crash or a kill leaves, and reports it.

Reading a trace from Python, for example for training, needs nothing but the standard library:

```python
import json

series = {}
rounds = []
with open("trace.jsonl") as handle:
    header = json.loads(handle.readline())
    for line in handle:
        entry = json.loads(line)
        if entry["trace"] == "series":
            series[entry["id"]] = (entry["metric"], tuple(sorted(entry["labels"].items())))
        elif entry["trace"] == "tick":
            rounds.append((entry["at"], {series[i]: v for i, v in entry["values"]}))
```

The decision and the alternatives are in [ADR 0016](adr/0016-traces-as-the-input-of-the-analysis.md).

## What is not built

The recorder and the replay are the first part of M8a. These are still missing:

- B4, B5 and B6 of [experiment E0](research-plan.md#e0-recorder-replay-and-baselines), which are interfaces or not built. B0 is `sysora replay` with `[models] enabled = false`, because a replay otherwise also runs the pack that the install carries, and B1 to B3, B7 and the metrics code are in `sysora-ml` ([evaluating a detector](evaluation.md), [the Bench](bench.md));
- the Lab environments that are virtual machines. The runner for the fault catalog, `sysora-lab`, exists;
- entity events in the trace, which wait for the entity layer;
- compression of rotated files, and the signing or hashing of a trace;
- a measurement of replay speed on a trace of several days, and of the recorder's memory with a tool that can see a few hundred kilobytes.

The recorder wrote the traces of the Lab campaigns, under injected faults: runs of about five minutes at one second on a laptop, and 80 runs of 14 minutes at ten seconds in four virtual machines. It has not run for days, and a full disk is covered only by the test that writes to `/dev/full`.
