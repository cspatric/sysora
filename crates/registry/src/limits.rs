pub const MANIFEST_LIMIT: u64 = 1 << 20;
pub const SIGNATURE_LIMIT: u64 = 1024;
const MAX_FILES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
}

impl Limits {
    pub fn for_budget(budget_bytes: u64) -> Self {
        Self { max_file_bytes: budget_bytes, max_total_bytes: budget_bytes, max_files: MAX_FILES }
    }
}
