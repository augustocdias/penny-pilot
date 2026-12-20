//! The weekly insight (spec #25, story 26): what the accounts of one currency spent over the seven
//! days ending on a given day, which categories took it, the targets the month has already gone
//! past and how the month so far compares with the same days of the month before.
//!
//! Nothing here is stored: every figure is totalled from the transactions and budgets the caller
//! already read, so the answer is computed on demand and never pushed. Amounts stay in one currency
//! (ADR-0012), and a category is totalled the way the budget view totals it, children included, so
//! the two surfaces never disagree about a parent.

use chrono::{Datelike, Days, NaiveDate};
use laravel_currency::Currency;
use serde::Serialize;

use crate::Violation;
use crate::budgets::{self, Budget, DaySpend, Period, Spend};
use crate::categories::Category;

/// How many categories the insight names, largest first (the weekly summary: its top three).
pub const TOP_CATEGORIES: usize = 3;

/// One category the trailing week spent on, its children included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TopCategory {
    pub category_id: i64,
    pub name: String,
    pub spent_minor: i64,
}

/// A target the month `as_of` falls in has gone past, as the budget view shows it under the same
/// rollover flag: the month's target and what the month recorded against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OverBudget {
    pub category_id: i64,
    pub name: String,
    pub budget_minor: i64,
    pub spent_minor: i64,
}

/// The month `as_of` falls in, so far, beside the same days of the month before. Counting the same
/// number of days keeps a month still running from being read as a drop against a whole month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MonthSpend {
    pub period: Period,
    /// Everything the month spent from its first day through `as_of`.
    pub spent_minor: i64,
    pub previous_period: Period,
    /// Everything the previous month spent over the same number of days, cut at its own end.
    pub previous_spent_minor: i64,
}

/// The insight as the API answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Insight {
    pub currency: Currency,
    /// The first day the trailing week counts.
    pub from: NaiveDate,
    /// The day the week ends on, and the day it was asked for.
    pub to: NaiveDate,
    /// Everything the week spent, categorized or not.
    pub spent_minor: i64,
    /// The categories the week spent most on, largest first, at most [`TOP_CATEGORIES`]. A parent
    /// carries its children's spend, so this list ranks categories rather than splitting the total.
    pub top_categories: Vec<TopCategory>,
    /// The targets the month of `to` has gone past, furthest past first.
    pub over_budget: Vec<OverBudget>,
    /// The month of `to` so far against the same days of the month before.
    pub month: MonthSpend,
}

/// Totals the week ending on `as_of`. `categories` are the live ones, `budgets` the targets stored
/// for `currency` and `spend` the expenses the caller read, reaching back to the first target when
/// `rollover` is on, so this call reads nothing else. `rollover` decides whether a target keeps the
/// surplus of earlier months, as the budget view is asked for it.
pub fn weekly(
    categories: &[Category],
    budgets: &[Budget],
    spend: &[DaySpend],
    as_of: NaiveDate,
    currency: Currency,
    rollover: bool,
) -> Result<Insight, Violation> {
    let from = as_of
        .checked_sub_days(Days::new(6))
        .ok_or_else(|| Violation::new("as_of", "The week before this day is off the calendar."))?;
    let period = Period::of(as_of);

    let spent_minor = spend
        .iter()
        .filter(|line| line.between(from, as_of))
        .fold(0i64, |total, line| total.saturating_add(line.amount_minor));

    Ok(Insight {
        currency,
        from,
        to: as_of,
        spent_minor,
        top_categories: top_categories(categories, spend, from, as_of, period, currency)?,
        over_budget: over_budget(categories, budgets, spend, period, currency, rollover)?,
        month: month_spend(spend, as_of),
    })
}

/// The categories the window spent most on, read from the budget view so a parent carries what its
/// children spent and the ranking counts the same money once.
fn top_categories(
    categories: &[Category],
    spend: &[DaySpend],
    from: NaiveDate,
    to: NaiveDate,
    period: Period,
    currency: Currency,
) -> Result<Vec<TopCategory>, Violation> {
    let lines = by_category(spend, from, to, period);
    let view = budgets::view(categories, &[], &lines, &[], period, currency, false)?;

    let mut top_categories: Vec<TopCategory> = view
        .lines
        .into_iter()
        .filter(|line| line.spent_minor != 0)
        .map(|line| TopCategory {
            category_id: line.category_id,
            name: line.name,
            spent_minor: line.spent_minor,
        })
        .collect();
    // A tie goes to the lower id, so the same week always answers in the same order.
    top_categories.sort_by(|left, right| {
        right
            .spent_minor
            .cmp(&left.spent_minor)
            .then(left.category_id.cmp(&right.category_id))
    });
    top_categories.truncate(TOP_CATEGORIES);

    Ok(top_categories)
}

/// The targets `period` has gone past, read from the budget view so a parent total and its rollover
/// rules answer as that view answers them, except that only recorded spend through `as_of` counts:
/// neither a scheduled projection nor a row dated later in the month is in the flag. A parent can
/// be flagged beside its children when what they spent together went past what they were given.
fn over_budget(
    categories: &[Category],
    budgets: &[Budget],
    spend: &[DaySpend],
    period: Period,
    currency: Currency,
    rollover: bool,
) -> Result<Vec<OverBudget>, Violation> {
    let month = by_category_per_month(spend, period);
    let view = budgets::view(categories, budgets, &month, &[], period, currency, rollover)?;

    let mut over_budget: Vec<OverBudget> = view
        .lines
        .into_iter()
        .filter(|line| line.remaining_minor.is_some_and(|remaining| remaining < 0))
        .map(|line| OverBudget {
            category_id: line.category_id,
            name: line.name,
            budget_minor: line.budget_minor.unwrap_or(0),
            spent_minor: line.spent_minor,
        })
        .collect();
    // Furthest past first; a tie goes to the lower id, so the answer never reorders by itself.
    over_budget.sort_by(|left, right| {
        let past = |line: &OverBudget| line.spent_minor.saturating_sub(line.budget_minor);
        past(right)
            .cmp(&past(left))
            .then(left.category_id.cmp(&right.category_id))
    });

    Ok(over_budget)
}

/// Totals the month of `as_of` so far, beside the same days of the month before.
fn month_spend(spend: &[DaySpend], as_of: NaiveDate) -> MonthSpend {
    let period = Period::of(as_of);
    let previous_period = period.previous();
    let previous_first = previous_period.first_day();
    let previous_last = previous_period.last_day();

    // A month shorter than today's day of the month answers with everything it had.
    let previous_last_counted = previous_first
        .checked_add_days(Days::new(u64::from(as_of.day()) - 1))
        .map(|day| day.min(previous_last))
        .unwrap_or(previous_last);

    let mut spent_minor = 0i64;
    let mut previous_spent_minor = 0i64;
    for line in spend {
        if line.between(period.first_day(), as_of) {
            spent_minor = spent_minor.saturating_add(line.amount_minor);
        } else if line.between(previous_first, previous_last_counted) {
            previous_spent_minor = previous_spent_minor.saturating_add(line.amount_minor);
        }
    }

    MonthSpend {
        period,
        spent_minor,
        previous_period,
        previous_spent_minor,
    }
}

/// The window's spend as the budget view reads it: one amount per category it classified, all
/// counted in `period` so a week reaching into the month before still ranks as this month's money.
fn by_category(spend: &[DaySpend], from: NaiveDate, to: NaiveDate, period: Period) -> Vec<Spend> {
    spend
        .iter()
        .filter(|line| line.between(from, to))
        .filter_map(|line| category_spend(line, period))
        .collect()
}

/// The spend of every month up to `period`, each line kept in the month its own day falls in, so
/// the carry walk sees what those months spent rather than zero.
fn by_category_per_month(spend: &[DaySpend], period: Period) -> Vec<Spend> {
    spend
        .iter()
        .filter_map(|line| {
            let month = Period::of(line.day);
            if month > period {
                return None;
            }

            category_spend(line, month)
        })
        .collect()
}

fn category_spend(line: &DaySpend, period: Period) -> Option<Spend> {
    line.category_id.map(|category_id| Spend {
        category_id,
        period,
        amount_minor: line.amount_minor,
    })
}

#[cfg(test)]
mod tests {
    use laravel_currency::Currency;

    use super::*;
    use crate::categories::Category;

    fn eur() -> Currency {
        Currency::of("EUR").expect("EUR is a currency")
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a calendar day")
    }

    /// Food → Groceries, Restaurants; Transport stands alone.
    fn tree() -> Vec<Category> {
        vec![
            Category::new(1, "Food", None),
            Category::new(2, "Groceries", Some(1)),
            Category::new(3, "Restaurants", Some(1)),
            Category::new(4, "Transport", None),
        ]
    }

    fn spent(category_id: Option<i64>, day: NaiveDate, amount_minor: i64) -> DaySpend {
        DaySpend {
            category_id,
            day,
            amount_minor,
        }
    }

    fn weekly(spend: &[DaySpend], as_of: NaiveDate) -> Insight {
        with_budgets(&[], spend, as_of, false)
    }

    fn with_budgets(
        budgets: &[Budget],
        spend: &[DaySpend],
        as_of: NaiveDate,
        rollover: bool,
    ) -> Insight {
        super::weekly(&tree(), budgets, spend, as_of, eur(), rollover).expect("a readable week")
    }

    fn budget(category_id: i64, period: &str, amount_minor: i64) -> Budget {
        Budget {
            category_id,
            period: Period::parse(period).expect("a period"),
            amount_minor,
            currency: eur(),
        }
    }

    #[test]
    fn the_week_counts_seven_days_ending_on_the_requested_day() {
        let as_of = day("2026-12-20");
        let spend = [
            spent(Some(4), day("2026-12-14"), 1_000),
            spent(Some(4), day("2026-12-20"), 2_000),
            spent(Some(4), day("2026-12-13"), 4_000),
            spent(Some(4), day("2026-12-21"), 8_000),
        ];

        let insight = weekly(&spend, as_of);

        assert_eq!(insight.from, day("2026-12-14"));
        assert_eq!(insight.to, day("2026-12-20"));
        assert_eq!(insight.spent_minor, 3_000);
        assert_eq!(insight.currency, eur());
    }

    #[test]
    fn the_week_names_the_three_categories_it_spent_most_on() {
        let as_of = day("2026-12-20");
        let spend = [
            spent(Some(2), day("2026-12-18"), 5_000),
            spent(Some(3), day("2026-12-18"), 9_000),
            spent(Some(4), day("2026-12-19"), 1_000),
            spent(Some(1), day("2026-12-17"), 7_000),
        ];

        let insight = weekly(&spend, as_of);

        // Food carries what its two children spent, so it ranks with them rather than beside them
        // at its own 7000, and Transport's 1000 is the week's smallest.
        let names: Vec<(&str, i64)> = insight
            .top_categories
            .iter()
            .map(|top| (top.name.as_str(), top.spent_minor))
            .collect();
        assert_eq!(
            names,
            [
                ("Food", 21_000),
                ("Restaurants", 9_000),
                ("Groceries", 5_000)
            ]
        );
        assert_eq!(insight.spent_minor, 22_000);
    }

    #[test]
    fn a_category_the_week_spent_the_same_on_keeps_its_id_order() {
        let as_of = day("2026-12-20");
        let spend = [
            spent(Some(4), day("2026-12-18"), 2_000),
            spent(Some(2), day("2026-12-19"), 2_000),
        ];

        let insight = weekly(&spend, as_of);

        // Food carries the 2000 Groceries spent, so all three tie on this week's money.
        let ids: Vec<i64> = insight
            .top_categories
            .iter()
            .map(|top| top.category_id)
            .collect();
        assert_eq!(ids, [1, 2, 4]);
    }

    #[test]
    fn spend_no_category_classified_counts_in_the_total_and_names_none() {
        let as_of = day("2026-12-20");
        let spend = [
            spent(None, day("2026-12-18"), 3_000),
            spent(Some(99), day("2026-12-19"), 1_000),
        ];

        let insight = weekly(&spend, as_of);

        assert_eq!(insight.spent_minor, 4_000);
        assert_eq!(insight.top_categories, []);
    }

    #[test]
    fn a_week_with_no_spend_totals_zero() {
        let insight = weekly(&[], day("2026-12-20"));

        assert_eq!(insight.spent_minor, 0);
        assert_eq!(insight.from, day("2026-12-14"));
        assert!(insight.top_categories.is_empty());
        assert!(insight.over_budget.is_empty());
        assert_eq!(insight.month.spent_minor, 0);
        assert_eq!(insight.month.previous_spent_minor, 0);
    }

    #[test]
    fn the_targets_the_month_went_past_come_furthest_past_first() {
        let as_of = day("2026-12-20");
        let budgets = [
            budget(2, "2026-12", 10_000),
            budget(3, "2026-12", 5_000),
            budget(4, "2026-12", 20_000),
        ];
        let spend = [
            spent(Some(2), day("2026-12-02"), 12_000),
            spent(Some(3), day("2026-12-03"), 9_000),
            spent(Some(4), day("2026-12-04"), 1_000),
        ];

        let insight = with_budgets(&budgets, &spend, as_of, false);

        // Food carries its two children's targets and their spend with them, so it is past too.
        let flagged: Vec<(&str, i64, i64)> = insight
            .over_budget
            .iter()
            .map(|line| (line.name.as_str(), line.budget_minor, line.spent_minor))
            .collect();
        assert_eq!(
            flagged,
            [
                ("Food", 15_000, 21_000),
                ("Restaurants", 5_000, 9_000),
                ("Groceries", 10_000, 12_000)
            ]
        );
    }

    #[test]
    fn a_category_without_a_target_is_never_flagged() {
        let as_of = day("2026-12-20");
        let budgets = [budget(2, "2026-12", 10_000)];
        let spend = [
            spent(Some(2), day("2026-12-02"), 4_000),
            spent(Some(4), day("2026-12-03"), 900_000),
        ];

        let insight = with_budgets(&budgets, &spend, as_of, false);

        assert!(insight.over_budget.is_empty());
    }

    #[test]
    fn a_target_of_another_month_is_not_flagged_by_this_month_s_spend() {
        let as_of = day("2026-12-20");
        let budgets = [budget(2, "2026-11", 10_000)];
        let spend = [spent(Some(2), day("2026-12-02"), 12_000)];

        let insight = with_budgets(&budgets, &spend, as_of, false);

        assert!(insight.over_budget.is_empty());
    }

    #[test]
    fn a_surplus_carried_in_decides_whether_the_target_is_flagged() {
        let as_of = day("2026-12-20");
        let budgets = [budget(2, "2026-11", 10_000), budget(2, "2026-12", 10_000)];
        let spend = [
            spent(Some(2), day("2026-11-10"), 4_000),
            spent(Some(2), day("2026-12-05"), 12_000),
        ];

        let without_carry = with_budgets(&budgets, &spend, as_of, false);
        let with_carry = with_budgets(&budgets, &spend, as_of, true);

        // December went 2000 past its own target; November left 6000 to carry against it.
        let flagged = |insight: &Insight| -> Vec<(String, i64, i64)> {
            insight
                .over_budget
                .iter()
                .map(|line| (line.name.clone(), line.budget_minor, line.spent_minor))
                .collect()
        };
        assert_eq!(
            flagged(&without_carry),
            [
                ("Food".to_owned(), 10_000, 12_000),
                ("Groceries".to_owned(), 10_000, 12_000)
            ]
        );
        assert_eq!(flagged(&with_carry), []);
    }

    #[test]
    fn the_carry_reads_what_each_earlier_month_spent() {
        let as_of = day("2026-12-20");
        let budgets = [
            budget(2, "2026-09", 10_000),
            budget(2, "2026-10", 10_000),
            budget(2, "2026-11", 10_000),
            budget(2, "2026-12", 10_000),
        ];
        // September, October and November each went 5000 past what they were given.
        let spend = [
            spent(Some(2), day("2026-09-10"), 15_000),
            spent(Some(2), day("2026-10-10"), 15_000),
            spent(Some(2), day("2026-11-10"), 15_000),
            spent(Some(2), day("2026-12-05"), 12_000),
        ];

        let insight = with_budgets(&budgets, &spend, as_of, true);

        // No earlier month left a surplus, so December's own 2000 over its target stands.
        let flagged: Vec<(&str, i64, i64)> = insight
            .over_budget
            .iter()
            .map(|line| (line.name.as_str(), line.budget_minor, line.spent_minor))
            .collect();
        assert_eq!(
            flagged,
            [("Food", 10_000, 12_000), ("Groceries", 10_000, 12_000)]
        );
    }

    #[test]
    fn the_month_so_far_sits_beside_the_same_days_of_the_month_before() {
        let as_of = day("2026-12-20");
        let spend = [
            spent(Some(2), day("2026-12-05"), 10_000),
            spent(Some(2), day("2026-12-20"), 5_000),
            spent(Some(2), day("2026-11-01"), 1_000),
            spent(Some(2), day("2026-11-20"), 4_000),
            spent(Some(2), day("2026-11-21"), 7_000),
        ];

        let insight = weekly(&spend, as_of);

        assert_eq!(insight.month.period.as_key(), "2026-12");
        assert_eq!(insight.month.spent_minor, 15_000);
        assert_eq!(insight.month.previous_period.as_key(), "2026-11");
        // November's 21st is past the twentieth day both months share.
        assert_eq!(insight.month.previous_spent_minor, 5_000);
    }

    #[test]
    fn a_month_shorter_than_this_day_of_the_month_counts_all_of_it() {
        let as_of = day("2026-03-31");
        let spend = [
            spent(Some(2), day("2026-02-01"), 1_000),
            spent(Some(2), day("2026-02-28"), 3_000),
            spent(Some(2), day("2026-03-02"), 2_000),
        ];

        let insight = weekly(&spend, as_of);

        assert_eq!(insight.month.period.as_key(), "2026-03");
        assert_eq!(insight.month.previous_period.as_key(), "2026-02");
        assert_eq!(insight.month.previous_spent_minor, 4_000);
        assert_eq!(insight.month.spent_minor, 2_000);
    }

    #[test]
    fn the_month_before_january_is_december_of_the_year_before() {
        let as_of = day("2026-01-10");
        let spend = [spent(Some(2), day("2025-12-03"), 6_000)];

        let insight = weekly(&spend, as_of);

        assert_eq!(insight.month.period.as_key(), "2026-01");
        assert_eq!(insight.month.spent_minor, 0);
        assert_eq!(insight.month.previous_period.as_key(), "2025-12");
        assert_eq!(insight.month.previous_spent_minor, 6_000);
    }
}
