#![allow(dead_code, clippy::cast_possible_truncation)]

pub mod ordinary;
pub mod secrets;

pub struct Rng(u64);

pub const ALNUM: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
pub const BASE64: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub const BASE64_URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
pub const HEX_LOWER: &str = "0123456789abcdef";
pub const UPPER_BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
pub const DIGITS: &str = "0123456789";
pub const PASSWORD: &str =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%^*-_.";

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    pub fn range(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low + 1)
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub fn text_between(&mut self, alphabet: &str, low: usize, high: usize) -> String {
        let length = self.range(low, high);
        self.text(alphabet, length)
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn text(&mut self, alphabet: &str, length: usize) -> String {
        let symbols: Vec<char> = alphabet.chars().collect();
        (0..length).map(|_| symbols[self.below(symbols.len())]).collect()
    }

    pub fn hex(&mut self, length: usize) -> String {
        self.text(HEX_LOWER, length)
    }

    pub fn uuid(&mut self) -> String {
        format!("{}-{}-{}-{}-{}", self.hex(8), self.hex(4), self.hex(4), self.hex(4), self.hex(12))
    }

    pub fn number(&mut self, low: usize, high: usize) -> String {
        self.range(low, high).to_string()
    }
}

pub const WORDS: &[&str] = &[
    "account",
    "agent",
    "alert",
    "api",
    "archive",
    "audit",
    "backup",
    "balance",
    "batch",
    "billing",
    "buffer",
    "build",
    "cache",
    "catalog",
    "certificate",
    "channel",
    "checkout",
    "client",
    "cluster",
    "collector",
    "config",
    "connection",
    "controller",
    "counter",
    "cron",
    "dashboard",
    "database",
    "deploy",
    "device",
    "disk",
    "dispatcher",
    "domain",
    "driver",
    "endpoint",
    "event",
    "exporter",
    "failover",
    "feature",
    "filter",
    "gateway",
    "handler",
    "health",
    "ingress",
    "inventory",
    "invoice",
    "job",
    "kernel",
    "keeper",
    "ledger",
    "listener",
    "loader",
    "mailer",
    "manager",
    "memory",
    "metrics",
    "migration",
    "monitor",
    "network",
    "node",
    "notifier",
    "operator",
    "orders",
    "package",
    "payment",
    "pipeline",
    "planner",
    "policy",
    "pool",
    "processor",
    "profile",
    "provider",
    "proxy",
    "queue",
    "reader",
    "registry",
    "replica",
    "report",
    "request",
    "resolver",
    "router",
    "scheduler",
    "search",
    "service",
    "session",
    "shipping",
    "snapshot",
    "storage",
    "stream",
    "subscriber",
    "sync",
    "tracker",
    "transfer",
    "upload",
    "user",
    "validator",
    "volume",
    "watcher",
    "worker",
    "writer",
];

pub fn snake(rng: &mut Rng, parts: usize) -> String {
    (0..parts).map(|_| *rng.pick(WORDS)).collect::<Vec<_>>().join("_")
}

pub fn kebab(rng: &mut Rng, parts: usize) -> String {
    (0..parts).map(|_| *rng.pick(WORDS)).collect::<Vec<_>>().join("-")
}

pub fn camel(rng: &mut Rng, parts: usize) -> String {
    (0..parts)
        .map(|_| {
            let word = *rng.pick(WORDS);
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}
