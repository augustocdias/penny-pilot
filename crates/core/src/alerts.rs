//! Alerts (spec #25, stories 27 and 29): the four conditions worth surfacing, each fired once per
//! period. A condition is about one subject — the category of a budget, the occurrence of a
//! scheduled rule — so the same subject firing again in the same period is the same alert and is
//! stored once. Read and dismiss state belong to the alert; sending it to a webhook is a delivery
//! the app retries (story 28).

use chrono::NaiveDate;
use laravel_currency::Currency;
use serde::Serialize;

use crate::Violation;
use crate::budgets::{BudgetView, Period, Spend};
use crate::categories::Category;
use crate::config::RuntimeConfig;
use crate::scheduled::Occurrence;

/// How much of a category's target counts as approaching it: the 80% default of story 27.
pub const APPROACHING_PERCENT: i64 = 80;

/// How many days before a scheduled transaction is due its alert fires.
pub const LEAD_DAYS: i64 = 3;

/// The condition an alert reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A category spent more than its target for the month.
    OverBudget,
    /// A category spent most of its target for the month.
    ApproachingBudget,
    /// One expense is far larger than the category's recent months.
    UnusualSpend,
    /// A scheduled transaction is due within [`LEAD_DAYS`].
    UpcomingScheduled,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OverBudget => "over_budget",
            Self::ApproachingBudget => "approaching_budget",
            Self::UnusualSpend => "unusual_spend",
            Self::UpcomingScheduled => "upcoming_scheduled",
        }
    }

    pub fn parse(code: &str) -> Result<Self, Violation> {
        match code {
            "over_budget" => Ok(Self::OverBudget),
            "approaching_budget" => Ok(Self::ApproachingBudget),
            "unusual_spend" => Ok(Self::UnusualSpend),
            "upcoming_scheduled" => Ok(Self::UpcomingScheduled),
            _ => Err(Violation::new("kind", format!("`{code}` is not an alert."))),
        }
    }
}

/// A condition that fired, before it is stored. `subject` names what the condition is about, so
/// [`key`](Self::key) is one string the database can hold unique: a category id for the budget
/// kinds, and the rule with the date it falls due for a scheduled one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAlert {
    pub kind: Kind,
    pub currency: Currency,
    pub category_id: Option<i64>,
    pub period: Period,
    /// The amount that triggered it: what the category spent, or what the expense cost.
    pub amount_minor: i64,
    pub subject: String,
}

impl NewAlert {
    /// What the database holds unique, so a condition fires once per subject per period.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.kind.as_str(),
            self.subject,
            self.period.as_key()
        )
    }
}

/// A stored alert, as the API answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Alert {
    pub id: i64,
    pub kind: Kind,
    pub currency: Currency,
    pub category_id: Option<i64>,
    pub period: Period,
    pub amount_minor: i64,
    /// When the user read it; `None` while it is unread.
    pub read_at: Option<i64>,
    /// When the user dismissed it; `None` while it is undismissed.
    pub dismissed_at: Option<i64>,
    pub webhook: Delivery,
}

/// How far the optional webhook post for one alert got (story 28).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Delivery {
    pub status: WebhookStatus,
    /// How many times the app posted it, retries included.
    pub attempts: u32,
    /// Why the last attempt failed, kept with the alert it failed to deliver.
    pub error: Option<String>,
}

impl Delivery {
    /// No webhook was configured when the alert fired, so nothing was posted.
    pub fn unconfigured() -> Self {
        Self {
            status: WebhookStatus::None,
            attempts: 0,
            error: None,
        }
    }

    /// The alert waits for its first post.
    pub fn queued() -> Self {
        Self {
            status: WebhookStatus::Pending,
            attempts: 0,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookStatus {
    /// Nothing to post to when the alert fired.
    None,
    /// Waiting for an attempt, or for the next one.
    Pending,
    /// Every configured webhook accepted it.
    Sent,
    /// The attempts ran out; the alert carries why.
    Failed,
}

impl WebhookStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Sent => "sent",
            Self::Failed => "failed",
        }
    }

    pub fn parse(code: &str) -> Result<Self, Violation> {
        match code {
            "none" => Ok(Self::None),
            "pending" => Ok(Self::Pending),
            "sent" => Ok(Self::Sent),
            "failed" => Ok(Self::Failed),
            _ => Err(Violation::new(
                "webhook_status",
                format!("`{code}` is not a delivery state."),
            )),
        }
    }
}

/// The budget conditions `view` reports: a category past its target spent is over budget, and one
/// that spent at least [`APPROACHING_PERCENT`] of it is approaching it. Only a leaf carries a target
/// of its own — a parent's total is the sum of its children's — so a parent never reports one.
pub fn budget_alerts(categories: &[Category], view: &BudgetView) -> Vec<NewAlert> {
    view.lines
        .iter()
        .filter(|line| {
            !categories
                .iter()
                .any(|category| category.parent_id == Some(line.category_id))
        })
        .filter_map(|line| {
            let target = line.budget_minor?;
            let kind = if line.spent_minor > target {
                Kind::OverBudget
            } else if line.spent_minor.saturating_mul(100)
                >= target.saturating_mul(APPROACHING_PERCENT)
            {
                Kind::ApproachingBudget
            } else {
                return None;
            };

            Some(NewAlert {
                kind,
                currency: view.currency,
                category_id: Some(line.category_id),
                period: view.period,
                amount_minor: line.spent_minor,
                subject: line.category_id.to_string(),
            })
        })
        .collect()
}

/// Whether one expense is far larger than its category's recent months (story 27). `trailing` holds
/// the category's monthly totals for the three months before it, so the average is their sum over
/// those three months. A category with no history at all cannot be unusual by the multiplier, so
/// before then only a configured absolute threshold can flag it (spec #25).
pub fn unusual_spend(
    line: &Spend,
    trailing: &[Spend],
    currency: Currency,
    config: &RuntimeConfig,
) -> Option<NewAlert> {
    let history: i64 = trailing
        .iter()
        .filter(|month| month.category_id == line.category_id && month.period < line.period)
        .map(|month| month.amount_minor)
        .sum();

    let unusual = if history == 0 {
        config
            .unusual_spend_threshold_minor
            .is_some_and(|threshold| line.amount_minor > threshold)
    } else {
        let average = history as f64 / 3.0;
        line.amount_minor as f64 > config.unusual_spend_multiplier as f64 * average
    };

    unusual.then(|| NewAlert {
        kind: Kind::UnusualSpend,
        currency,
        category_id: Some(line.category_id),
        period: line.period,
        amount_minor: line.amount_minor,
        subject: line.category_id.to_string(),
    })
}

/// The dates the rules project within [`LEAD_DAYS`] of `today`, so a bill is announced before it is
/// taken. `today` counts: a rule due today is still ahead of the user.
pub fn upcoming_alerts(occurrences: &[Occurrence], today: NaiveDate) -> Vec<NewAlert> {
    occurrences
        .iter()
        .filter(|occurrence| {
            let lead = (occurrence.due_on - today).num_days();
            (0..=LEAD_DAYS).contains(&lead)
        })
        .map(|occurrence| NewAlert {
            kind: Kind::UpcomingScheduled,
            currency: occurrence.currency,
            category_id: Some(occurrence.category_id),
            period: Period::of(occurrence.due_on),
            amount_minor: occurrence.amount_minor,
            subject: format!("{}@{}", occurrence.rule_id, occurrence.due_on),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use laravel_currency::Currency;

    use super::*;
    use crate::budgets::{BudgetLine, Period, Spend, view};
    use crate::categories::Category;

    fn eur() -> Currency {
        Currency::of("EUR").expect("EUR is a currency")
    }

    fn period(text: &str) -> Period {
        Period::parse(text).expect("a calendar month")
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a calendar day")
    }

    fn category(id: i64, parent_id: Option<i64>) -> Category {
        Category {
            id,
            name: format!("Category {id}"),
            parent_id,
        }
    }

    /// What the view shows for one category: its target, what it spent, and nothing else moving.
    fn line(category_id: i64, budget_minor: Option<i64>, spent_minor: i64) -> BudgetLine {
        BudgetLine {
            category_id,
            name: format!("Category {category_id}"),
            parent_id: None,
            budget_minor,
            carry_minor: 0,
            spent_minor,
            projected_minor: 0,
            committed_minor: spent_minor,
            remaining_minor: budget_minor.map(|budget| budget - spent_minor),
        }
    }

    fn view_of(month: &str, lines: Vec<BudgetLine>) -> BudgetView {
        BudgetView {
            period: period(month),
            currency: eur(),
            rollover: false,
            lines,
        }
    }

    #[test]
    fn a_category_past_its_target_is_over_budget() {
        let lines = view_of("2026-12", vec![line(7, Some(10_000), 12_500)]);

        let alerts = budget_alerts(&[category(7, None)], &lines);

        assert_eq!(
            alerts,
            [NewAlert {
                kind: Kind::OverBudget,
                currency: eur(),
                category_id: Some(7),
                period: period("2026-12"),
                amount_minor: 12_500,
                subject: "7".to_owned(),
            }]
        );
    }

    #[test]
    fn four_fifths_of_a_target_is_approaching_it_and_less_is_nothing() {
        let approaching = budget_alerts(
            &[category(7, None)],
            &view_of("2026-12", vec![line(7, Some(10_000), 8_000)]),
        );
        assert_eq!(approaching.len(), 1);
        assert_eq!(approaching[0].kind, Kind::ApproachingBudget);

        // Spending the whole target is not past it, so the month is still only approaching.
        let whole = budget_alerts(
            &[category(7, None)],
            &view_of("2026-12", vec![line(7, Some(10_000), 10_000)]),
        );
        assert_eq!(whole[0].kind, Kind::ApproachingBudget);

        assert!(
            budget_alerts(
                &[category(7, None)],
                &view_of("2026-12", vec![line(7, Some(10_000), 7_999)]),
            )
            .is_empty()
        );
    }

    #[test]
    fn a_category_without_a_target_reports_nothing() {
        assert!(
            budget_alerts(
                &[category(7, None)],
                &view_of("2026-12", vec![line(7, None, 90_000)]),
            )
            .is_empty()
        );
    }

    #[test]
    fn a_parent_reports_its_children_and_never_a_target_of_its_own() {
        let categories = [
            category(1, None),
            category(2, Some(1)),
            category(3, Some(1)),
        ];
        // The parent's total is its children's, so it carries the same 16 000 spent: over its own
        // 15 000, which is why it must not report that as an alert of its own.
        let spent = view_of(
            "2026-12",
            vec![
                line(1, Some(15_000), 16_000),
                line(2, Some(10_000), 12_000),
                line(3, Some(5_000), 4_000),
            ],
        );

        let alerts = budget_alerts(&categories, &spent);

        assert_eq!(
            alerts
                .iter()
                .map(|alert| (alert.category_id, alert.kind))
                .collect::<Vec<_>>(),
            [
                (Some(2), Kind::OverBudget),
                (Some(3), Kind::ApproachingBudget)
            ]
        );
    }

    #[test]
    fn the_key_is_one_alert_per_condition_per_subject_per_period() {
        let one = NewAlert {
            kind: Kind::OverBudget,
            currency: eur(),
            category_id: Some(7),
            period: period("2026-12"),
            amount_minor: 1,
            subject: "7".to_owned(),
        };
        let another_category = NewAlert {
            category_id: Some(8),
            subject: "8".to_owned(),
            ..one.clone()
        };
        let another_month = NewAlert {
            period: period("2027-01"),
            ..one.clone()
        };
        let another_condition = NewAlert {
            kind: Kind::ApproachingBudget,
            ..one.clone()
        };

        assert_eq!(one.key(), "over_budget:7:2026-12");
        assert_ne!(one.key(), another_category.key());
        assert_ne!(one.key(), another_month.key());
        assert_ne!(one.key(), another_condition.key());
    }

    /// The three months before `period` at a steady 2 000 a month, so the average is 2 000.
    fn steady_history(category_id: i64) -> Vec<Spend> {
        ["2026-09", "2026-10", "2026-11"]
            .into_iter()
            .map(|month| Spend {
                category_id,
                period: period(month),
                amount_minor: 2_000,
            })
            .collect()
    }

    fn spend(category_id: i64, month: &str, amount_minor: i64) -> Spend {
        Spend {
            category_id,
            period: period(month),
            amount_minor,
        }
    }

    #[test]
    fn an_expense_past_three_times_the_recent_average_is_unusual() {
        let history = steady_history(7);

        let above = unusual_spend(
            &spend(7, "2026-12", 6_001),
            &history,
            eur(),
            &RuntimeConfig::default(),
        )
        .expect("3× the average is unusual");
        assert_eq!(above.kind, Kind::UnusualSpend);
        assert_eq!(above.amount_minor, 6_001);
        assert_eq!(above.key(), "unusual_spend:7:2026-12");

        assert!(
            unusual_spend(
                &spend(7, "2026-12", 6_000),
                &history,
                eur(),
                &RuntimeConfig::default(),
            )
            .is_none()
        );
    }

    #[test]
    fn a_category_with_no_history_needs_a_configured_threshold_to_be_unusual() {
        let no_history = unusual_spend(
            &spend(7, "2026-12", 900_000),
            &[],
            eur(),
            &RuntimeConfig::default(),
        );
        assert!(no_history.is_none());

        let configured = RuntimeConfig {
            unusual_spend_threshold_minor: Some(50_000),
            ..RuntimeConfig::default()
        };
        assert!(
            unusual_spend(&spend(7, "2026-12", 50_000), &[], eur(), &configured).is_none(),
            "the threshold is passed, not reached"
        );
        assert!(unusual_spend(&spend(7, "2026-12", 50_001), &[], eur(), &configured).is_some());
    }

    #[test]
    fn the_average_counts_only_the_months_before_this_one_of_this_category() {
        let mut history = steady_history(7);
        // Another category's months and this month's own spend never feed the average.
        history.push(spend(8, "2026-10", 900_000));
        history.push(spend(7, "2026-12", 900_000));

        assert!(
            unusual_spend(
                &spend(7, "2026-12", 5_000),
                &history,
                eur(),
                &RuntimeConfig::default(),
            )
            .is_none()
        );
    }

    fn occurrence(rule_id: i64, due_on: &str) -> Occurrence {
        Occurrence {
            rule_id,
            category_id: 7,
            currency: eur(),
            amount_minor: 12_000,
            due_on: day(due_on),
        }
    }

    #[test]
    fn a_rule_due_within_three_days_is_announced_and_a_later_one_is_not() {
        let occurrences = [
            occurrence(1, "2026-12-21"),
            occurrence(2, "2026-12-22"),
            occurrence(3, "2026-12-24"),
            occurrence(4, "2026-12-25"),
            occurrence(5, "2026-12-20"),
        ];

        let alerts = upcoming_alerts(&occurrences, day("2026-12-21"));

        assert_eq!(
            alerts
                .iter()
                .map(|alert| alert.subject.as_str())
                .collect::<Vec<_>>(),
            ["1@2026-12-21", "2@2026-12-22", "3@2026-12-24"]
        );
        assert_eq!(alerts[0].kind, Kind::UpcomingScheduled);
        assert_eq!(alerts[0].amount_minor, 12_000);
        assert_eq!(alerts[0].period, period("2026-12"));
    }

    #[test]
    fn each_due_date_of_a_rule_is_its_own_alert() {
        let alerts = upcoming_alerts(
            &[occurrence(1, "2026-12-21"), occurrence(1, "2027-01-21")],
            day("2026-12-21"),
        );

        assert_eq!(alerts.len(), 1);
        assert_ne!(
            alerts[0].key(),
            upcoming_alerts(&[occurrence(1, "2027-01-21")], day("2027-01-18"))[0].key()
        );
    }

    #[test]
    fn a_stored_code_reads_back_as_the_condition_it_names() {
        for kind in [
            Kind::OverBudget,
            Kind::ApproachingBudget,
            Kind::UnusualSpend,
            Kind::UpcomingScheduled,
        ] {
            assert_eq!(Kind::parse(kind.as_str()), Ok(kind));
        }
        for status in [
            WebhookStatus::None,
            WebhookStatus::Pending,
            WebhookStatus::Sent,
            WebhookStatus::Failed,
        ] {
            assert_eq!(WebhookStatus::parse(status.as_str()), Ok(status));
        }

        assert!(Kind::parse("mood").is_err());
        assert!(WebhookStatus::parse("trying").is_err());
    }

    /// A view built by the budget rules themselves, so the alert reads the same totals the budget
    /// view answers with.
    #[test]
    fn the_alert_reads_the_view_the_budget_rules_build() {
        let categories = [category(1, None), category(2, Some(1))];
        let spend = [Spend {
            category_id: 2,
            period: period("2026-12"),
            amount_minor: 9_000,
        }];
        let budgets = [crate::budgets::Budget {
            category_id: 2,
            period: period("2026-12"),
            amount_minor: 10_000,
            currency: eur(),
        }];

        let built = view(
            &categories,
            &budgets,
            &spend,
            &[],
            period("2026-12"),
            eur(),
            false,
        )
        .expect("a view");

        let alerts = budget_alerts(&categories, &built);

        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, Kind::ApproachingBudget);
        assert_eq!(alerts[0].amount_minor, 9_000);
    }
}
