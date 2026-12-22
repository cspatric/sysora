#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitLimits {
    pub max_object_bytes: u64,
    pub max_delta_depth: usize,
    pub max_packs: usize,
    pub max_refs: usize,
    pub max_tree_entries: usize,
    pub max_config_bytes: u64,
    pub max_packed_refs_bytes: u64,
    pub max_index_bytes: u64,
    pub max_index_entries: usize,
    pub cache_bytes: usize,
    pub verify_loose_objects: bool,
}

impl Default for GitLimits {
    fn default() -> Self {
        Self {
            max_object_bytes: 64 * 1024 * 1024,
            max_delta_depth: 4_100,
            max_packs: 256,
            max_refs: 100_000,
            max_tree_entries: 1_000_000,
            max_config_bytes: 1024 * 1024,
            max_packed_refs_bytes: 64 * 1024 * 1024,
            max_index_bytes: 128 * 1024 * 1024,
            max_index_entries: 1_000_000,
            cache_bytes: 32 * 1024 * 1024,
            verify_loose_objects: true,
        }
    }
}
