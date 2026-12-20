//! Runtime tunables (ADR-0010): the per-user settings the SQLite file holds, so a change applies
//! to the next request. App/behavior settings stay in `config.toml` and need a restart.

use serde::{Deserialize, Serialize};

use crate::Violation;

/// The tunables a change applies to without a restart.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RuntimeConfig {
    /// Whether a budget view carries the unused surplus of earlier months.
    pub budget_rollover: bool,
    /// How many times a category's trailing 3-month average an expense must reach to be unusual.
    pub unusual_spend_multiplier: f32,
    /// The amount that is unusual before a category has three months of history; unset means the
    /// multiplier alone decides once history exists (spec #25).
    pub unusual_spend_threshold_minor: Option<i64>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            budget_rollover: false,
            unusual_spend_multiplier: 3.0,
            unusual_spend_threshold_minor: None,
        }
    }
}

impl RuntimeConfig {
    /// A multiplier of zero or less could never flag a spend, and a negative threshold is not an
    /// amount, so both are refused instead of stored.
    pub fn validate(self) -> Result<Self, Violation> {
        if !self.unusual_spend_multiplier.is_finite() || self.unusual_spend_multiplier <= 0.0 {
            return Err(Violation::new(
                "unusual_spend_multiplier",
                "The unusual-spend multiplier is a positive number.",
            ));
        }

        if self
            .unusual_spend_threshold_minor
            .is_some_and(|threshold| threshold < 0)
        {
            return Err(Violation::new(
                "unusual_spend_threshold_minor",
                "The unusual-spend threshold is zero or positive minor units, or unset.",
            ));
        }

        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_database_rolls_nothing_over_and_flags_three_times_the_average() {
        let config = RuntimeConfig::default();

        assert!(!config.budget_rollover);
        assert_eq!(config.unusual_spend_multiplier, 3.0);
        assert_eq!(config.unusual_spend_threshold_minor, None);
    }

    #[test]
    fn a_raised_multiplier_or_absolute_threshold_is_a_valid_tunable() {
        let raised = RuntimeConfig {
            budget_rollover: true,
            unusual_spend_multiplier: 2.5,
            unusual_spend_threshold_minor: Some(50_000),
        };

        assert!(raised.validate().is_ok());
        assert!(RuntimeConfig::default().validate().is_ok());
    }

    #[test]
    fn a_multiplier_that_could_never_flag_a_spend_is_refused() {
        for multiplier in [0.0, -1.5, f32::NAN, f32::INFINITY] {
            let error = RuntimeConfig {
                unusual_spend_multiplier: multiplier,
                ..RuntimeConfig::default()
            }
            .validate()
            .expect_err("a multiplier beyond zero is refused");

            assert_eq!(error.field, "unusual_spend_multiplier");
        }
    }

    #[test]
    fn a_threshold_below_zero_is_not_an_amount() {
        let error = RuntimeConfig {
            unusual_spend_threshold_minor: Some(-1),
            ..RuntimeConfig::default()
        }
        .validate()
        .expect_err("a negative threshold is refused");

        assert_eq!(error.field, "unusual_spend_threshold_minor");
    }
}
