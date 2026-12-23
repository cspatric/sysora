use std::collections::BTreeMap;
use std::path::Path;

use crate::CollectError;

pub(crate) const MAX_SECTIONS: usize = 64;

#[derive(Debug, Default)]
pub(crate) struct Table<'a> {
    sections: BTreeMap<&'a str, BTreeMap<&'a str, u64>>,
}

impl<'a> Table<'a> {
    pub(crate) fn parse(path: &Path, text: &'a str) -> Result<Self, CollectError> {
        let mut table = Self::default();
        let mut lines = text.lines();
        while let Some(header) = lines.next() {
            let Some((name, columns)) = header.split_once(':') else {
                return Err(CollectError::parse(path, "a line has no section name"));
            };
            let values = lines
                .next()
                .and_then(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .ok_or_else(|| {
                CollectError::parse(path, format!("{name} has no value line"))
            })?;
            let names: Vec<&str> = columns.split_whitespace().collect();
            let numbers: Vec<&str> = values.split_whitespace().collect();
            if names.len() != numbers.len() {
                return Err(CollectError::parse(path, format!("{name} has unequal lines")));
            }
            if table.sections.len() >= MAX_SECTIONS && !table.sections.contains_key(name) {
                return Err(CollectError::parse(path, "too many sections"));
            }
            let section = table.sections.entry(name).or_default();
            for (column, number) in names.into_iter().zip(numbers) {
                if let Ok(value) = number.parse() {
                    section.insert(column, value);
                }
            }
        }
        if table.sections.is_empty() {
            return Err(CollectError::parse(path, "there are no sections"));
        }
        Ok(table)
    }

    pub(crate) fn get(&self, section: &str, column: &str) -> Option<u64> {
        self.sections.get(section)?.get(column).copied()
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::path::Path;

    use super::{MAX_SECTIONS, Table};

    const SNMP: &str = "Ip: Forwarding DefaultTTL\nIp: 1 64\nTcp: MaxConn CurrEstab\nTcp: -1 7\nUdp: InErrors RcvbufErrors\nUdp: 3 4\n";

    #[test]
    fn a_header_and_a_value_line_give_the_named_columns() {
        let table = Table::parse(Path::new("x"), SNMP).unwrap();
        assert_eq!(table.get("Udp", "RcvbufErrors"), Some(4));
        assert_eq!(table.get("Ip", "DefaultTTL"), Some(64));
        assert_eq!(table.get("Tcp", "CurrEstab"), Some(7));
    }

    #[test]
    fn a_value_that_is_not_an_unsigned_number_is_left_out() {
        let table = Table::parse(Path::new("x"), SNMP).unwrap();
        assert_eq!(table.get("Tcp", "MaxConn"), None);
    }

    #[test]
    fn unknown_sections_and_columns_are_absent() {
        let table = Table::parse(Path::new("x"), SNMP).unwrap();
        assert_eq!(table.get("Icmp", "InMsgs"), None);
        assert_eq!(table.get("Udp", "Nope"), None);
    }

    #[test]
    fn a_header_without_its_values_or_with_a_different_count_is_malformed() {
        let path = Path::new("x");
        assert!(Table::parse(path, "Ip: A B\n").is_err());
        assert!(Table::parse(path, "Ip: A B\nTcp: 1 2\n").is_err());
        assert!(Table::parse(path, "Ip: A B\nIp: 1\n").is_err());
        assert!(Table::parse(path, "no colon here\nx\n").is_err());
        assert!(Table::parse(path, "").is_err());
    }

    fn sections(count: usize) -> String {
        let mut text = String::new();
        for index in 0..count {
            writeln!(text, "S{index}: A\nS{index}: 1").unwrap();
        }
        text
    }

    #[test]
    fn the_number_of_sections_is_bounded() {
        let many = sections(MAX_SECTIONS + 1);
        assert!(Table::parse(Path::new("x"), &many).is_err());
        let fits = sections(MAX_SECTIONS);
        assert!(Table::parse(Path::new("x"), &fits).is_ok());
    }

    #[test]
    fn random_text_never_panics() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..500 {
            let text: String = (0..80)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    b" :\nA1-x"[usize::try_from(seed % 7).unwrap()] as char
                })
                .collect();
            let _ = Table::parse(Path::new("x"), &text);
        }
    }
}
