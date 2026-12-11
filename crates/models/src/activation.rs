use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    Identity,
    Relu,
    Tanh,
    Sigmoid,
}

impl Activation {
    pub fn apply(self, value: f32) -> f32 {
        match self {
            Self::Identity => value,
            Self::Relu => value.max(0.0),
            Self::Tanh => value.tanh(),
            Self::Sigmoid => 1.0 / (1.0 + (-value).exp()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Activation;

    #[test]
    fn identity_returns_the_input() {
        assert!((Activation::Identity.apply(-3.5) + 3.5).abs() < f32::EPSILON);
    }

    #[test]
    fn relu_clamps_negative_values() {
        assert!(Activation::Relu.apply(-2.0).abs() < f32::EPSILON);
        assert!((Activation::Relu.apply(2.0) - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn sigmoid_is_centered_and_saturates() {
        assert!((Activation::Sigmoid.apply(0.0) - 0.5).abs() < 1e-6);
        assert!(Activation::Sigmoid.apply(100.0) > 0.999);
        assert!(Activation::Sigmoid.apply(-100.0) < 0.001);
    }

    #[test]
    fn tanh_is_odd() {
        let positive = Activation::Tanh.apply(0.7);
        let negative = Activation::Tanh.apply(-0.7);
        assert!((positive + negative).abs() < 1e-6);
    }

    #[test]
    fn serializes_as_snake_case() {
        let parsed: Vec<Activation> = toml::from_str::<
            std::collections::BTreeMap<String, Vec<Activation>>,
        >(r#"list = ["identity", "relu", "tanh", "sigmoid"]"#)
        .unwrap()
        .remove("list")
        .unwrap();
        assert_eq!(
            parsed,
            [Activation::Identity, Activation::Relu, Activation::Tanh, Activation::Sigmoid]
        );
    }
}
