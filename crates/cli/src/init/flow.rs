use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::LogFormat;
use sysora_collectors::{CgroupSettings, CollectorKind};
use sysora_prompt::{Choice, Confirm, Input, MultiSelect, PromptError, Prompter, Select, Terminal};

use super::scan::{Readiness, Scan, describe};
use super::session::Session;
use super::setup::{Records, Setup};
use super::{document, files};
use crate::locations::Locations;
use crate::{CliError, Outcome, render};

pub(crate) const TAGLINE: &str = "Observe Linux hosts with small local models";

const INTERVALS: [(&str, &str, u64); 4] = [
    ("every 2 seconds", "finer detail, a little more CPU", 2),
    ("every 10 seconds", "recommended", 10),
    ("every 30 seconds", "", 30),
    ("every minute", "the lightest", 60),
];
const DEFAULT_INTERVAL: usize = 1;
const LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];
const DEFAULT_LEVEL: usize = 2;
const RECORD_BYTES_PER_ROUND: f64 = 2_200.0;
const SECONDS_PER_DAY: f64 = 86_400.0;
const NEXT_STEPS: &str = "sysora doctor        check this host against the new configuration\n\
sysora diagnose      run a short check and see what the observers find\n\
sysora agent start   start the agent in the background\n\
sysora status        show what a running agent reports\n\
sysora stop          stop the agent again";

enum Review {
    Save,
    StartOver,
    Cancel,
}

pub(crate) fn run<T: Terminal>(
    prompter: &mut Prompter<T>,
    session: &Session,
) -> Result<Outcome, CliError> {
    prompter.banner(TAGLINE)?;
    prompter.intro("Sysora setup")?;
    configure(prompter, session)
}

pub(crate) fn configure<T: Terminal>(
    prompter: &mut Prompter<T>,
    session: &Session,
) -> Result<Outcome, CliError> {
    let outcome = Interview::start(prompter, session).and_then(|mut interview| interview.conduct());
    settle(prompter, outcome, Outcome::Interrupted)
}

pub(crate) fn settle<T: Terminal, R>(
    prompter: &mut Prompter<T>,
    outcome: Result<R, CliError>,
    interrupted: R,
) -> Result<R, CliError> {
    match outcome {
        Err(CliError::Prompt(error)) if error.is_cancellation() => {
            prompter.cancelled("Cancelled. Nothing was written.")?;
            Ok(interrupted)
        }
        other => other,
    }
}

struct Interview<'a, T: Terminal> {
    prompter: &'a mut Prompter<T>,
    session: &'a Session,
    scan: Scan,
}

impl<'a, T: Terminal> Interview<'a, T> {
    fn start(prompter: &'a mut Prompter<T>, session: &'a Session) -> Result<Self, CliError> {
        let scan = prompter.task("Looking at this host", || {
            Scan::run(&session.paths, &session.models, &session.socket, session.now)
        })?;
        Ok(Self { prompter, session, scan })
    }

    fn conduct(&mut self) -> Result<Outcome, CliError> {
        self.show_host()?;
        loop {
            let setup = self.ask()?;
            let config = setup.config();
            let text = document::render(&config)?;
            document::verify(&text, &config)?;
            let path = if self.session.dry_run { None } else { Some(self.target()?) };
            match self.review(&text, path.as_deref())? {
                Review::Save => return self.save(path.as_deref(), &text),
                Review::StartOver => {}
                Review::Cancel => return Err(PromptError::Cancelled.into()),
            }
        }
    }

    fn show_host(&mut self) -> Result<(), CliError> {
        let scan = &self.scan;
        let privileges = if self.session.locations.is_root() {
            "root, so the setup is system-wide"
        } else {
            "a regular user, so the setup is for your user"
        };
        let mut lines = vec![
            format!("environment   {}", scan.environment),
            format!("collectors    {} of {} can run here", scan.runnable(), scan.collectors.len()),
        ];
        let missing = scan.unavailable();
        if !missing.is_empty() {
            let names: Vec<&str> = missing.iter().map(|kind| kind.as_str()).collect();
            lines.push(format!("unavailable   {}", names.join(", ")));
        }
        lines.push(format!("models        {}", scan.models));
        lines.push(format!("privileges    {privileges}"));
        self.prompter.note("This host", &lines.join("\n"))?;
        Ok(())
    }

    fn ask(&mut self) -> Result<Setup, CliError> {
        let mut setup = Setup::defaults(&self.session.locations);
        setup.interval = self.interval()?;
        setup.collectors = self.collectors()?;
        (setup.containers, setup.container_names) = self.containers(&setup.collectors)?;
        setup.records = self.records()?;
        setup.status = self.status()?;
        setup.recorder = self.recorder(setup.interval)?;
        self.advanced(&mut setup)?;
        Ok(setup)
    }

    fn interval(&mut self) -> Result<Duration, CliError> {
        let choices: Vec<Choice> = INTERVALS
            .iter()
            .map(|(label, hint, _)| {
                let choice = Choice::new(*label);
                if hint.is_empty() { choice } else { choice.hint(*hint) }
            })
            .chain([Choice::new("Another interval")])
            .collect();
        let title = "How often should the agent look at this host?";
        let picked =
            self.prompter.select(Select::new(title, &choices).initial(DEFAULT_INTERVAL))?;
        match INTERVALS.get(picked) {
            Some((_, _, seconds)) => Ok(Duration::from_secs(*seconds)),
            None => self.custom_interval(),
        }
    }

    fn custom_interval(&mut self) -> Result<Duration, CliError> {
        let validator = |text: &str| -> Result<(), String> {
            match sysora_telemetry::duration::parse(text.trim()) {
                Ok(value) if value >= Duration::from_secs(1) => Ok(()),
                Ok(_) => Err("The interval must be at least 1 second".to_owned()),
                Err(_) => Err("Use a number and a unit, like 45s, 5m or 1h".to_owned()),
            }
        };
        let answer = self
            .prompter
            .input(Input::new("How long between two looks?").initial("30s").validate(&validator))?;
        Ok(sysora_telemetry::duration::parse(answer.trim()).unwrap_or(Duration::from_secs(10)))
    }

    fn collectors(&mut self) -> Result<BTreeSet<CollectorKind>, CliError> {
        let choices: Vec<Choice> = self
            .scan
            .collectors
            .iter()
            .map(|report| {
                let what = describe(report.kind);
                let (hint, checked) = match &report.readiness {
                    Readiness::Ready => (what.to_owned(), true),
                    Readiness::Limited(why) => {
                        (format!("{what}, limited here{}", because(why)), true)
                    }
                    Readiness::Unavailable(why) => {
                        (format!("not available here{}", because(why)), false)
                    }
                };
                Choice::new(report.kind.as_str()).hint(hint).checked(checked)
            })
            .collect();
        let picked = self.prompter.multiselect(
            MultiSelect::new("Which collectors should run?", &choices).required(true),
        )?;
        Ok(picked.into_iter().map(|index| self.scan.collectors[index].kind).collect())
    }

    fn containers(
        &mut self,
        collectors: &BTreeSet<CollectorKind>,
    ) -> Result<(Vec<String>, bool), CliError> {
        if !collectors.contains(&CollectorKind::Cgroup) || self.scan.containers.is_empty() {
            return Ok((Vec::new(), false));
        }
        let choices: Vec<Choice> = self
            .scan
            .containers
            .iter()
            .map(|group| {
                Choice::new(group.label)
                    .hint(format!("{} found, {}", group.count, group.pattern))
                    .checked(true)
            })
            .collect();
        let picked = self.prompter.multiselect(
            MultiSelect::new("Which containers should be followed one by one?", &choices)
                .required(false),
        )?;
        let groups: Vec<_> = picked.iter().map(|index| &self.scan.containers[*index]).collect();
        let found: usize = groups.iter().map(|group| group.count).sum();
        let limit = CgroupSettings::default().max_cgroups;
        let patterns: Vec<String> = groups.iter().map(|group| group.pattern.clone()).collect();
        let docker = groups.iter().any(|group| group.docker);
        if found > limit {
            self.prompter.info(&format!(
                "{found} containers match, and the agent follows up to {limit} at a time (max_cgroups)."
            ))?;
        }
        let names = if docker && self.scan.docker_socket {
            self.prompter.warning(
                "Names come from the Docker socket. Access to that socket is root-equivalent, so the agent would hold it.",
            )?;
            let title = "Show container names instead of ids?";
            self.prompter.confirm(Confirm::new(title).initial(false))?
        } else {
            false
        };
        Ok((patterns, names))
    }

    fn records(&mut self) -> Result<Records, CliError> {
        let choices = [
            Choice::new("Print them on the screen").hint("stdout, the default"),
            Choice::new("Write them to a file").hint("one JSON record per line, rotated"),
            Choice::new("Both"),
        ];
        let title = "Where should the agent send its findings and incidents?";
        let picked = self.prompter.select(Select::new(title, &choices))?;
        if picked == 0 {
            return Ok(Records::Stdout);
        }
        let default = self.session.locations.records_file();
        let path = self.path_input("Which file?", &default)?;
        Ok(if picked == 1 { Records::File(path) } else { Records::Both(path) })
    }

    fn status(&mut self) -> Result<Option<PathBuf>, CliError> {
        let default = self.session.locations.status_file();
        let choices = [
            Choice::new("Recommended place").hint(default.display().to_string()),
            Choice::new("Another place").hint("you type the path"),
            Choice::new("No status file")
                .hint("status, health, agent start and stop no longer work"),
        ];
        let title = "Where should the agent keep its status file?";
        match self.prompter.select(Select::new(title, &choices))? {
            0 => Ok(Some(default)),
            1 => Ok(Some(self.path_input("Which file?", &default)?)),
            _ => Ok(None),
        }
    }

    fn recorder(&mut self, interval: Duration) -> Result<Option<PathBuf>, CliError> {
        let per_day = RECORD_BYTES_PER_ROUND * SECONDS_PER_DAY / interval.as_secs_f64();
        self.prompter.info(&format!(
            "A trace records every round, so a host can be replayed later and models trained on it. About {} a day at this interval.",
            render::bytes(per_day)
        ))?;
        if !self.prompter.confirm(Confirm::new("Record every round to a trace?").initial(false))? {
            return Ok(None);
        }
        let default = self.session.locations.trace_file();
        Ok(Some(self.path_input("Which trace file?", &default)?))
    }

    fn advanced(&mut self, setup: &mut Setup) -> Result<(), CliError> {
        let title = "Change advanced settings? Log level and format, memory for models.";
        if !self.prompter.confirm(Confirm::new(title).initial(false))? {
            return Ok(());
        }
        let levels: Vec<Choice> = LEVELS.iter().map(|level| Choice::new(*level)).collect();
        let level = self.prompter.select(
            Select::new("How much should the agent log?", &levels).initial(DEFAULT_LEVEL),
        )?;
        LEVELS[level].clone_into(&mut setup.log_level);
        let formats = [
            Choice::new("text").hint("for people"),
            Choice::new("json").hint("for log collectors"),
        ];
        let format = self.prompter.select(Select::new("In which format?", &formats))?;
        setup.log_format = if format == 1 { LogFormat::Json } else { LogFormat::Text };
        let validator = |text: &str| -> Result<(), String> {
            match text.trim().parse::<u64>() {
                Ok(megabytes) if megabytes > 0 => Ok(()),
                _ => Err("Give a whole number of megabytes, at least 1".to_owned()),
            }
        };
        let initial = setup.model_budget_mb.to_string();
        let answer = self.prompter.input(
            Input::new("How many megabytes may the models use?")
                .initial(&initial)
                .validate(&validator),
        )?;
        setup.model_budget_mb = answer.trim().parse().unwrap_or(setup.model_budget_mb);
        Ok(())
    }

    fn target(&mut self) -> Result<PathBuf, CliError> {
        let session = self.session;
        let mut chosen = match &session.output {
            Some(path) => path.clone(),
            None => self.location()?,
        };
        loop {
            if session.force || !chosen.exists() {
                return Ok(chosen);
            }
            self.prompter.warning(&format!("{} already exists.", chosen.display()))?;
            let question = "Replace it? A backup of the old file is kept.";
            if self.prompter.confirm(Confirm::new(question).initial(false))? {
                return Ok(chosen);
            }
            chosen = self.path_input("Where should it be saved instead?", &chosen)?;
        }
    }

    fn location(&mut self) -> Result<PathBuf, CliError> {
        let locations = &self.session.locations;
        let default = locations.config_target();
        let scope = if locations.is_root() {
            "System-wide"
        } else if default == Locations::system_config() {
            "System-wide, needs root"
        } else {
            "For your user"
        };
        let choices = [
            Choice::new(scope).hint(default.display().to_string()),
            Choice::new("Another place").hint("you type the path"),
        ];
        let title = "Where should the configuration be saved?";
        match self.prompter.select(Select::new(title, &choices))? {
            0 => Ok(default),
            _ => self.path_input("Which file?", &default),
        }
    }

    fn path_input(&mut self, title: &str, default: &Path) -> Result<PathBuf, CliError> {
        let locations = &self.session.locations;
        let validator = |text: &str| -> Result<(), String> {
            let path = locations.expand(text.trim());
            if !path.is_absolute() {
                Err("Use an absolute path, for example /var/lib/sysora/sysora.toml".to_owned())
            } else if path.is_dir() {
                Err("That is a directory, give a file name".to_owned())
            } else {
                Ok(())
            }
        };
        let initial = default.display().to_string();
        let answer =
            self.prompter.input(Input::new(title).initial(&initial).validate(&validator))?;
        Ok(locations.expand(answer.trim()))
    }

    fn review(&mut self, text: &str, path: Option<&Path>) -> Result<Review, CliError> {
        self.prompter.note("Your configuration", text.trim_end())?;
        let save = match path {
            Some(path) => format!("Save to {}", path.display()),
            None => "Finish without saving".to_owned(),
        };
        let choices = [Choice::new(save), Choice::new("Start over"), Choice::new("Cancel")];
        let picked = self.prompter.select(Select::new("Is this right?", &choices))?;
        Ok(match picked {
            0 => Review::Save,
            1 => Review::StartOver,
            _ => Review::Cancel,
        })
    }

    fn save(&mut self, path: Option<&Path>, text: &str) -> Result<Outcome, CliError> {
        let Some(path) = path else {
            self.prompter.outro("Dry run: nothing was written")?;
            return Ok(Outcome::Success);
        };
        let written = match files::write(path, text, self.session.now) {
            Ok(written) => written,
            Err(error) => {
                if matches!(&error, CliError::Write { source, .. }
                    if source.kind() == io::ErrorKind::PermissionDenied)
                {
                    self.prompter.warning(
                        "Permission denied. Run the setup as root, or choose a location you own with --output.",
                    )?;
                }
                return Err(error);
            }
        };
        self.prompter.success(&format!("Saved {}", path.display()))?;
        if let Some(backup) = &written.backup {
            self.prompter.info(&format!("The previous file is kept as {}", backup.display()))?;
        }
        self.remind(path)?;
        self.prompter.note("Next steps", NEXT_STEPS)?;
        self.prompter.outro("Sysora is ready")?;
        Ok(Outcome::Success)
    }

    fn remind(&mut self, path: &Path) -> Result<(), CliError> {
        let locations = &self.session.locations;
        if !locations.config_candidates().iter().any(|candidate| candidate == path) {
            self.prompter.warning(
                "Sysora does not look there by default. Pass --config <path>, or set SYSORA_CONFIG, when you run it.",
            )?;
        } else if Some(path.to_path_buf()) == locations.user_config()
            && Locations::system_config().is_file()
        {
            self.prompter.info(
                "A system-wide file also exists at /etc/sysora/sysora.toml. For you, this user file takes precedence.",
            )?;
        }
        Ok(())
    }
}

fn because(why: &str) -> String {
    if why.is_empty() { String::new() } else { format!(": {why}") }
}

#[cfg(test)]
mod tests;
