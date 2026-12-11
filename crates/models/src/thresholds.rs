use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    pub warning: f64,
    pub critical: f64,
}

impl Thresholds {
    pub fn is_valid(&self) -> bool {
        self.warning.is_finite()
            && self.critical.is_finite()
            && self.warning > 0.0
            && self.warning <= self.critical
            && self.critical <= 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::Thresholds;

    #[test]
    fn accepts_ordered_thresholds_inside_the_unit_interval() {
        assert!(Thresholds { warning: 0.6, critical: 0.9 }.is_valid());
        assert!(Thresholds { warning: 0.9, critical: 0.9 }.is_valid());
    }

    #[test]
    fn rejects_everything_else() {
        assert!(!Thresholds { warning: 0.9, critical: 0.6 }.is_valid());
        assert!(!Thresholds { warning: 0.0, critical: 0.5 }.is_valid());
        assert!(!Thresholds { warning: 0.5, critical: 1.5 }.is_valid());
        assert!(!Thresholds { warning: f64::NAN, critical: 0.5 }.is_valid());
    }
}
