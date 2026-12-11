const MEGABYTE: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryBudget {
    bytes: usize,
}

impl MemoryBudget {
    pub const fn from_bytes(bytes: usize) -> Self {
        Self { bytes }
    }

    pub fn from_megabytes(megabytes: u64) -> Self {
        let bytes = usize::try_from(megabytes.saturating_mul(MEGABYTE)).unwrap_or(usize::MAX);
        Self { bytes }
    }

    pub const fn bytes(self) -> usize {
        self.bytes
    }

    pub const fn remaining_after(self, used: usize) -> usize {
        self.bytes.saturating_sub(used)
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryBudget;

    #[test]
    fn converts_megabytes_to_bytes() {
        assert_eq!(MemoryBudget::from_megabytes(100).bytes(), 104_857_600);
    }

    #[test]
    fn saturates_instead_of_overflowing() {
        assert_eq!(MemoryBudget::from_megabytes(u64::MAX).bytes(), usize::MAX);
    }

    #[test]
    fn the_remainder_never_goes_negative() {
        let budget = MemoryBudget::from_bytes(1_000);
        assert_eq!(budget.remaining_after(400), 600);
        assert_eq!(budget.remaining_after(5_000), 0);
    }
}
