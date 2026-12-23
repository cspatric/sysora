#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub(crate) pid: u32,
    pub(crate) comm: String,
    pub(crate) state: char,
    pub(crate) parent: u32,
    pub(crate) cpu_ticks: u64,
    pub(crate) threads: u32,
    pub(crate) start_ticks: u64,
    pub(crate) rss_pages: u64,
}

const STATE: usize = 0;
const PARENT: usize = 1;
const USER_TICKS: usize = 11;
const SYSTEM_TICKS: usize = 12;
const THREADS: usize = 17;
const START_TICKS: usize = 19;
const RSS_PAGES: usize = 21;

pub(crate) fn parse(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = text.get(..open)?.trim().parse().ok()?;
    let comm = text.get(open + 1..close)?.to_owned();
    let fields: Vec<&str> = text.get(close + 1..)?.split_ascii_whitespace().take(22).collect();
    let number = |index: usize| -> Option<u64> { fields.get(index)?.parse().ok() };
    let state = fields.get(STATE)?.chars().next()?;
    Some(Stat {
        pid,
        comm,
        state,
        parent: u32::try_from(number(PARENT)?).ok()?,
        cpu_ticks: number(USER_TICKS)?.saturating_add(number(SYSTEM_TICKS)?),
        threads: u32::try_from(number(THREADS)?).ok()?,
        start_ticks: number(START_TICKS)?,
        rss_pages: number(RSS_PAGES)?,
    })
}

pub(crate) const NAME_LIMIT: usize = 32;

pub(crate) fn clean_name(comm: &str) -> String {
    comm.chars()
        .take(NAME_LIMIT)
        .map(|character| {
            if character.is_ascii_alphanumeric()
                || matches!(character, '.' | '_' | '-' | '+' | ':' | '@')
            {
                character
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Stat, clean_name, parse};

    fn line(comm: &str, tail: &str) -> String {
        format!("4242 ({comm}) {tail}")
    }

    const TAIL: &str = "S 1 4242 4242 0 -1 4194560 100 0 0 0 700 300 0 0 20 0 8 0 9999 1000000 321 18446744073709551615 0 0";

    #[test]
    fn the_fields_are_taken_from_the_documented_positions() {
        assert_eq!(
            parse(&line("worker", TAIL)),
            Some(Stat {
                pid: 4242,
                comm: "worker".into(),
                state: 'S',
                parent: 1,
                cpu_ticks: 1000,
                threads: 8,
                start_ticks: 9999,
                rss_pages: 321,
            })
        );
    }

    #[test]
    fn spaces_and_parentheses_in_the_command_name_do_not_shift_the_fields() {
        let stat = parse(&line("a (b) c", TAIL)).unwrap();
        assert_eq!(stat.comm, "a (b) c");
        assert_eq!(stat.parent, 1);
        assert_eq!(stat.start_ticks, 9999);
        let stat = parse(&line(") 9 9 9 (", TAIL)).unwrap();
        assert_eq!(stat.start_ticks, 9999);
    }

    #[test]
    fn malformed_lines_are_rejected_not_guessed() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("4242 worker S 1"), None);
        assert_eq!(parse("4242 (worker S 1"), None);
        assert_eq!(parse("x (worker) S 1 2 3"), None);
        assert_eq!(parse(&line("worker", "S 1 4242")), None);
        let short = "S 1 4242 4242 0 -1 4194560 100 0 0 0 700 300 0 0 20 0 8 0 9999 1000000";
        assert_eq!(parse(&line("worker", short)), None);
        let bad = TAIL.replace(" 700 ", " seven ");
        assert_eq!(parse(&line("worker", &bad)), None);
        let overflow = TAIL.replace(" 8 0 9999", " 99999999999 0 9999");
        assert_eq!(parse(&line("worker", &overflow)), None);
    }

    #[test]
    fn names_keep_a_safe_alphabet_and_a_bounded_length() {
        assert_eq!(clean_name("my worker/1"), "my_worker_1");
        assert_eq!(clean_name("a.b-c_d+e:f@g"), "a.b-c_d+e:f@g");
        assert_eq!(clean_name("naïve\n"), "na_ve_");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 32);
        assert_eq!(clean_name(""), "");
    }
}
