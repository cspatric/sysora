use sysora_secret::{harden_process, is_hardened};

#[test]
fn hardening_turns_core_dumps_off_and_the_process_undumpable() {
    harden_process().unwrap();
    assert!(is_hardened());
    let limits = std::fs::read_to_string("/proc/self/limits").unwrap();
    let core = limits.lines().find(|line| line.starts_with("Max core file size")).unwrap();
    let fields: Vec<&str> = core.split_whitespace().collect();
    assert_eq!(&fields[4..6], ["0", "0"], "{core}");
}
