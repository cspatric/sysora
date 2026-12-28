use thiserror::Error;

use crate::class::DataClass;

pub const MAX_FALLBACKS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub provider: String,
    pub class: DataClass,
}

impl Target {
    pub fn new(provider: impl Into<String>, class: DataClass) -> Self {
        Self { provider: provider.into(), class }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FallbackError {
    #[error("role `{role}` names provider `{provider}` more than once")]
    Duplicate { role: String, provider: String },
    #[error(
        "role `{role}`: fallback `{fallback}` is `{fallback_class}` but the primary `{primary}` is `{primary_class}`, and a fallback may never be more external than the primary"
    )]
    WeakensClass {
        role: String,
        primary: String,
        primary_class: DataClass,
        fallback: String,
        fallback_class: DataClass,
    },
    #[error("role `{role}` lists {count} fallbacks and the limit is {MAX_FALLBACKS}")]
    TooMany { role: String, count: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackPlan {
    role: String,
    targets: Vec<Target>,
}

impl FallbackPlan {
    pub fn new(
        role: impl Into<String>,
        primary: Target,
        fallbacks: Vec<Target>,
    ) -> Result<Self, FallbackError> {
        let role = role.into();
        if fallbacks.len() > MAX_FALLBACKS {
            return Err(FallbackError::TooMany { role, count: fallbacks.len() });
        }
        let mut targets = vec![primary];
        for fallback in fallbacks {
            let primary = &targets[0];
            if targets.iter().any(|known| known.provider == fallback.provider) {
                return Err(FallbackError::Duplicate { role, provider: fallback.provider });
            }
            if !primary.class.may_fall_back_to(fallback.class) {
                return Err(FallbackError::WeakensClass {
                    role,
                    primary: primary.provider.clone(),
                    primary_class: primary.class,
                    fallback: fallback.provider,
                    fallback_class: fallback.class,
                });
            }
            targets.push(fallback);
        }
        Ok(Self { role, targets })
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn primary(&self) -> &Target {
        &self.targets[0]
    }

    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub fn fallbacks(&self) -> &[Target] {
        &self.targets[1..]
    }
}

#[cfg(test)]
mod tests {
    use super::{FallbackError, FallbackPlan, MAX_FALLBACKS, Target};
    use crate::class::DataClass;

    fn target(name: &str, class: DataClass) -> Target {
        Target::new(name, class)
    }

    #[test]
    fn a_plan_keeps_the_order_the_operator_wrote() {
        let plan = FallbackPlan::new(
            "reasoner",
            target("cloud", DataClass::External),
            vec![target("lab", DataClass::Private), target("box", DataClass::Local)],
        )
        .unwrap();
        let names: Vec<&str> = plan.targets().iter().map(|entry| entry.provider.as_str()).collect();
        assert_eq!(names, ["cloud", "lab", "box"]);
        assert_eq!(plan.primary().provider, "cloud");
        assert_eq!(plan.fallbacks().len(), 2);
        assert_eq!(plan.role(), "reasoner");
    }

    #[test]
    fn a_fallback_to_a_more_external_provider_is_refused_with_both_names() {
        let error = FallbackPlan::new(
            "coder",
            target("box", DataClass::Local),
            vec![target("cloud", DataClass::External)],
        )
        .unwrap_err();
        assert!(matches!(error, FallbackError::WeakensClass { .. }));
        let text = error.to_string();
        assert!(
            text.contains("`cloud`") && text.contains("`box`") && text.contains("coder"),
            "{text}"
        );
        assert!(
            FallbackPlan::new(
                "coder",
                target("lab", DataClass::Private),
                vec![target("cloud", DataClass::External)]
            )
            .is_err()
        );
    }

    #[test]
    fn a_provider_cannot_appear_twice_and_the_list_is_short() {
        let duplicate = FallbackPlan::new(
            "r",
            target("a", DataClass::Local),
            vec![target("a", DataClass::Local)],
        );
        assert!(matches!(duplicate, Err(FallbackError::Duplicate { .. })));
        let many: Vec<Target> = (0..=MAX_FALLBACKS)
            .map(|index| target(&format!("p{index}"), DataClass::Local))
            .collect();
        let too_many = FallbackPlan::new("r", target("main", DataClass::Local), many);
        assert!(matches!(too_many, Err(FallbackError::TooMany { count: 5, .. })));
    }

    #[test]
    fn no_plan_can_ever_lower_the_data_class() {
        let mut state = 0x0123_4567_89ab_cdef_u64;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
        };
        let mut accepted = 0;
        let mut refused = 0;
        for _ in 0..5000 {
            let primary = target("p0", DataClass::ALL[next(3)]);
            let count = next(MAX_FALLBACKS + 2);
            let fallbacks: Vec<Target> = (1..=count)
                .map(|index| target(&format!("p{index}"), DataClass::ALL[next(3)]))
                .collect();
            let all_same_or_closer = fallbacks.iter().all(|entry| entry.class <= primary.class);
            match FallbackPlan::new("r", primary.clone(), fallbacks) {
                Ok(plan) => {
                    accepted += 1;
                    assert!(all_same_or_closer && count <= MAX_FALLBACKS);
                    assert!(plan.targets().iter().all(|entry| entry.class <= plan.primary().class));
                }
                Err(FallbackError::WeakensClass { fallback_class, primary_class, .. }) => {
                    refused += 1;
                    assert!(fallback_class > primary_class);
                    assert!(!all_same_or_closer);
                }
                Err(FallbackError::TooMany { .. }) => assert!(count > MAX_FALLBACKS),
                Err(FallbackError::Duplicate { .. }) => panic!("the names are distinct"),
            }
        }
        assert!(accepted > 100 && refused > 100, "{accepted} accepted, {refused} refused");
    }
}
