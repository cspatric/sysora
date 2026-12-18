use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, Default)]
pub struct IdSource(Arc<AtomicU64>);

impl IdSource {
    pub fn next(&self) -> String {
        let number = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        format!("call_{number}")
    }
}

#[cfg(test)]
mod tests {
    use super::IdSource;

    #[test]
    fn ids_are_unique_across_clones() {
        let source = IdSource::default();
        let copy = source.clone();
        assert_eq!(source.next(), "call_1");
        assert_eq!(copy.next(), "call_2");
        assert_eq!(source.next(), "call_3");
    }
}
