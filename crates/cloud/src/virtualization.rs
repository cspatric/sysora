use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader};

use serde::{Deserialize, Serialize};

use crate::Sources;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Virtualization {
    BareMetal,
    Virtual,
    #[default]
    Unknown,
}

impl Virtualization {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BareMetal => "bare_metal",
            Self::Virtual => "virtual",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Virtualization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub(crate) fn detect(sources: &Sources) -> Virtualization {
    let Ok(file) = File::open(sources.paths().proc_path("cpuinfo")) else {
        return Virtualization::Unknown;
    };
    let hypervisor = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .find_map(|line| flags_of(&line).map(has_hypervisor_flag));
    match hypervisor {
        Some(true) => Virtualization::Virtual,
        Some(false) => Virtualization::BareMetal,
        None => Virtualization::Unknown,
    }
}

fn flags_of(line: &str) -> Option<&str> {
    let (key, value) = line.split_once(':')?;
    (key.trim() == "flags").then_some(value)
}

fn has_hypervisor_flag(flags: &str) -> bool {
    flags.split_whitespace().any(|flag| flag == "hypervisor")
}

#[cfg(test)]
mod tests {
    use super::{Virtualization, detect};
    use crate::testing::{ARM_CPUINFO, FakeHost, METAL_CPUINFO, VM_CPUINFO};

    #[test]
    fn the_hypervisor_flag_means_virtual() {
        let host = FakeHost::new().proc("cpuinfo", VM_CPUINFO);
        assert_eq!(detect(&host.sources()), Virtualization::Virtual);
    }

    #[test]
    fn flags_without_the_hypervisor_flag_mean_bare_metal() {
        let host = FakeHost::new().proc("cpuinfo", METAL_CPUINFO);
        assert_eq!(detect(&host.sources()), Virtualization::BareMetal);
    }

    #[test]
    fn a_cpuinfo_without_a_flags_line_is_unknown() {
        let host = FakeHost::new().proc("cpuinfo", ARM_CPUINFO);
        assert_eq!(detect(&host.sources()), Virtualization::Unknown);
    }

    #[test]
    fn an_unreadable_or_empty_cpuinfo_is_unknown() {
        assert_eq!(detect(&FakeHost::new().sources()), Virtualization::Unknown);
        let empty = FakeHost::new().proc("cpuinfo", "");
        assert_eq!(detect(&empty.sources()), Virtualization::Unknown);
    }

    #[test]
    fn only_a_whole_word_counts_as_the_flag() {
        let host = FakeHost::new().proc("cpuinfo", "flags\t: fpu xhypervisor hypervisor_like\n");
        assert_eq!(detect(&host.sources()), Virtualization::BareMetal);
    }

    #[test]
    fn only_the_first_flags_line_is_considered() {
        let host = FakeHost::new()
            .proc("cpuinfo", "flags\t: fpu vme\nprocessor\t: 1\nflags\t: fpu hypervisor\n");
        assert_eq!(detect(&host.sources()), Virtualization::BareMetal);
    }

    #[test]
    fn lines_without_a_separator_are_ignored() {
        let host = FakeHost::new().proc("cpuinfo", "garbage\n\nflags: hypervisor\n");
        assert_eq!(detect(&host.sources()), Virtualization::Virtual);
    }

    #[test]
    fn as_str_matches_the_serialized_name() {
        for variant in [Virtualization::BareMetal, Virtualization::Virtual, Virtualization::Unknown]
        {
            let serialized = serde_json::to_string(&variant).unwrap();
            assert_eq!(serialized, format!("\"{}\"", variant.as_str()));
            assert_eq!(variant.to_string(), variant.as_str());
        }
    }
}
