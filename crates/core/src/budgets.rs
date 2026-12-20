//! Budgets (spec #25): a monthly spending target per category, compared against the spend the
//! month recorded. A parent carries no target of its own — its total is the sum of its children
//! — and an unused surplus rolls into later months only in what the view displays, so the stored
//! rows never change with the toggle.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use laravel_currency::Currency;
use serde::{Serialize, Serializer};

use crate::Violation;
use crate::categories::Category;

/// One calendar month: the period a budget is set for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Period {
    year: i32,
    month: u32,
}

impl Period {
    /// Reads the `YYYY-MM` a client sends. Anything else is refused rather than guessed at.
    pub fn parse(text: &str) -> Result<Self, Violation> {
        let (year, month) = text.split_once('-').ok_or_else(invalid_period)?;

        if year.len() != 4
            || month.len() != 2
            || !year.chars().all(|digit| digit.is_ascii_digit())
            || !month.chars().all(|digit| digit.is_ascii_digit())
        {
            return Err(invalid_period());
        }

        let month: u32 = month.parse().map_err(|_| invalid_period())?;
        if !(1..=12).contains(&month) {
            return Err(invalid_period());
        }

        Ok(Self {
            year: year.parse().map_err(|_| invalid_period())?,
            month,
        })
    }

    /// The period a day falls in.
    pub fn of(day: NaiveDate) -> Self {
        use chrono::Datelike;

        Self {
            year: day.year(),
            month: day.month(),
        }
    }

    /// The `YYYY-MM` key the `budget.period` column stores.
    pub fn as_key(self) -> String {
        format!("{year:04}-{month:02}", year = self.year, month = self.month)
    }

    pub fn first_day(self) -> NaiveDate {
        NaiveDate::from_ymd_opt(self.year, self.month, 1).expect("a parsed period names a day")
    }

    /// The month after this one, so a view can bound the month it shows.
    pub fn next(self) -> Self {
        match self.month {
            12 => Self {
                year: self.year + 1,
                month: 1,
            },
            month => Self {
                year: self.year,
                month: month + 1,
            },
        }
    }

    /// The month before this one, so a view can compare with it.
    pub fn previous(self) -> Self {
        match self.month {
            1 => Self {
                year: self.year - 1,
                month: 12,
            },
            month => Self {
                year: self.year,
                month: month - 1,
            },
        }
    }

    /// The last day this month holds, so a span of days can stop at it.
    pub fn last_day(self) -> NaiveDate {
        self.next()
            .first_day()
            .pred_opt()
            .expect("the day before a month begins is inside the month before it")
    }

    /// How many months run from this one to `to`, both included. Zero or negative when `to` is
    /// earlier, so a caller can check a span before walking it.
    pub fn months_to(self, to: Self) -> i32 {
        (to.year - self.year) * 12 + to.month as i32 - self.month as i32 + 1
    }
}

impl Serialize for Period {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_key())
    }
}

impl<'de> serde::Deserialize<'de> for Period {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = <String as serde::Deserialize>::deserialize(deserializer)?;

        Self::parse(&key).map_err(serde::de::Error::custom)
    }
}

fn invalid_period() -> Violation {
    Violation::new("period", "A budget period is `YYYY-MM`.")
}

/// A stored monthly target for one category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Budget {
    pub category_id: i64,
    pub period: Period,
    pub amount_minor: i64,
    pub currency: Currency,
}

/// A requested budget, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBudget {
    pub category_id: i64,
    pub period: Period,
    pub amount_minor: i64,
    pub currency: Currency,
}

impl NewBudget {
    /// A target of zero is a real one (spend nothing); a negative target is refused.
    pub fn validate(self) -> Result<Self, Violation> {
        if self.amount_minor < 0 {
            return Err(Violation::new(
                "amount_minor",
                "A budget is zero or positive minor units.",
            ));
        }

        Ok(self)
    }

    pub fn into_budget(self) -> Budget {
        Budget {
            category_id: self.category_id,
            period: self.period,
            amount_minor: self.amount_minor,
            currency: self.currency,
        }
    }
}

/// What one category recorded as spend in one month. The caller adds up the transactions it read;
/// this is the amount core totals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spend {
    pub category_id: i64,
    pub period: Period,
    pub amount_minor: i64,
}

/// What one category spent on one day, already allocated the way the budget view allocates it: a
/// split names the category of each line and a plain expense its own, so the same money is never
/// counted twice. `category_id` is `None` for spend no category classified, which counts in a total
/// but names no category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySpend {
    pub category_id: Option<i64>,
    pub day: NaiveDate,
    pub amount_minor: i64,
}

impl DaySpend {
    /// Whether the line falls inside the window, both ends counted.
    pub fn between(&self, from: NaiveDate, to: NaiveDate) -> bool {
        self.day >= from && self.day <= to
    }
}

/// One category as the budget view shows it for the requested month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BudgetLine {
    pub category_id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    /// The month's target: a leaf's own row, or the sum of the rows below a parent.
    pub budget_minor: Option<i64>,
    /// Unused surplus carried in from earlier months; always zero when the toggle is off.
    pub carry_minor: i64,
    /// What the month recorded.
    pub spent_minor: i64,
    /// What the scheduled rules project for the month.
    pub projected_minor: i64,
    /// `spent_minor + projected_minor`: what the month obliges.
    pub committed_minor: i64,
    /// `budget_minor + carry_minor - committed_minor`, absent when the month has no target.
    pub remaining_minor: Option<i64>,
}

/// Every live category with its target, carry and spend for one month of one currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BudgetView {
    pub period: Period,
    pub currency: Currency,
    pub rollover: bool,
    pub lines: Vec<BudgetLine>,
}

/// Totals every category for `period`. `budgets` are the stored rows of `currency`, `spend` the
/// expense amounts already added up per category and month, and `projected` what the scheduled
/// rules project, so this call only reads them. A projection is never stored: it counts as
/// committed spend while the real transaction is still entered by hand.
pub fn view(
    categories: &[Category],
    budgets: &[Budget],
    spend: &[Spend],
    projected: &[Spend],
    period: Period,
    currency: Currency,
    rollover: bool,
) -> Result<BudgetView, Violation> {
    let mut lookup = Lookup {
        budgets: HashMap::new(),
        spend: HashMap::new(),
        projected: HashMap::new(),
    };

    for budget in budgets {
        lookup
            .budgets
            .insert((budget.category_id, budget.period), budget.amount_minor);
    }

    for spend in spend {
        *lookup
            .spend
            .entry((spend.category_id, spend.period))
            .or_default() += spend.amount_minor;
    }

    for projection in projected {
        *lookup
            .projected
            .entry((projection.category_id, projection.period))
            .or_default() += projection.amount_minor;
    }

    let children = children(categories);
    let carried = lookup.carried(categories, &children, period, rollover)?;

    let mut path = Vec::new();
    let mut lines = Vec::with_capacity(categories.len());
    for category in categories {
        let (budget, spent, projected) =
            lookup.totals(category.id, period, &children, &mut path)?;
        let carry = carried.get(&category.id).copied().unwrap_or(0);
        let committed = spent.saturating_add(projected);

        lines.push(BudgetLine {
            category_id: category.id,
            name: category.name.clone(),
            parent_id: category.parent_id,
            budget_minor: budget,
            carry_minor: carry,
            spent_minor: spent,
            projected_minor: projected,
            committed_minor: committed,
            remaining_minor: budget
                .map(|budget| budget.saturating_add(carry).saturating_sub(committed)),
        });
    }

    Ok(BudgetView {
        period,
        currency,
        rollover,
        lines,
    })
}

struct Lookup {
    budgets: HashMap<(i64, Period), i64>,
    spend: HashMap<(i64, Period), i64>,
    projected: HashMap<(i64, Period), i64>,
}

impl Lookup {
    /// A category's target, spend and projection for one month, with everything below it added
    /// in. A parent's target is the sum of its children's, so a row stored against a parent
    /// never counts.
    fn totals(
        &self,
        id: i64,
        month: Period,
        children: &HashMap<i64, Vec<i64>>,
        path: &mut Vec<i64>,
    ) -> Result<(Option<i64>, i64, i64), Violation> {
        if path.contains(&id) {
            return Err(Violation::new(
                "category_id",
                "The category tree has a cycle.",
            ));
        }
        path.push(id);

        let below = children.get(&id).map(Vec::as_slice).unwrap_or_default();
        let mut budget = below
            .is_empty()
            .then(|| self.budgets.get(&(id, month)).copied())
            .flatten();
        let mut spent = 0i64;
        let mut projected = 0i64;

        for child in below {
            let (child_budget, child_spent, child_projected) =
                self.totals(*child, month, children, path)?;
            budget = add(budget, child_budget)?;
            spent = spent.saturating_add(child_spent);
            projected = projected.saturating_add(child_projected);
        }

        spent = spent.saturating_add(self.spent(id, month));
        projected = projected.saturating_add(self.projected(id, month));
        path.pop();

        Ok((budget, spent, projected))
    }

    /// What each category carried into `period`. Every month from the first one with a target
    /// leaves its own target minus its spend, and an overspent month leaves nothing. A parent
    /// pools its children, so a child's overspend eats what a sibling saved. Only actual spend
    /// counts: a projection is a month's obligation, not money that was left over.
    fn carried(
        &self,
        categories: &[Category],
        children: &HashMap<i64, Vec<i64>>,
        period: Period,
        rollover: bool,
    ) -> Result<HashMap<i64, i64>, Violation> {
        let mut carried: HashMap<i64, i64> = HashMap::new();
        if !rollover {
            return Ok(carried);
        }

        let Some(first) = self.budgets.keys().map(|(_, period)| *period).min() else {
            return Ok(carried);
        };

        let mut month = first;
        let mut path = Vec::new();
        while month < period {
            for category in categories {
                let (budget, spent, _) = self.totals(category.id, month, children, &mut path)?;
                let carried = carried.entry(category.id).or_default();
                *carried = carried
                    .saturating_add(budget.unwrap_or(0))
                    .saturating_sub(spent)
                    .max(0);
            }

            month = month.next();
        }

        Ok(carried)
    }

    fn spent(&self, id: i64, month: Period) -> i64 {
        self.spend.get(&(id, month)).copied().unwrap_or(0)
    }

    fn projected(&self, id: i64, month: Period) -> i64 {
        self.projected.get(&(id, month)).copied().unwrap_or(0)
    }
}

/// A parent names its children. A category stored under a soft-deleted parent keeps no edge, so
/// it totals on its own rather than vanishing from the view.
fn children(categories: &[Category]) -> HashMap<i64, Vec<i64>> {
    let live: HashSet<i64> = categories.iter().map(|category| category.id).collect();
    let mut children: HashMap<i64, Vec<i64>> = HashMap::new();

    for category in categories {
        let Some(parent_id) = category.parent_id else {
            continue;
        };

        if live.contains(&parent_id) {
            children.entry(parent_id).or_default().push(category.id);
        }
    }

    children
}

/// Adds two optional totals, refusing one the storage type cannot hold: a saturated parent would
/// not be the sum of its children.
fn add(left: Option<i64>, right: Option<i64>) -> Result<Option<i64>, Violation> {
    if left.is_none() && right.is_none() {
        return Ok(None);
    }

    left.unwrap_or(0)
        .checked_add(right.unwrap_or(0))
        .map(Some)
        .ok_or_else(|| {
            Violation::new(
                "amount_minor",
                "The budgets below this category are too large to add up.",
            )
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

    fn period(key: &str) -> Period {
        Period::parse(key).expect("a period")
    }

    fn category(id: i64, name: &str, parent_id: Option<i64>) -> Category {
        Category::new(id, name, parent_id)
    }

    fn budget(category_id: i64, period: Period, amount_minor: i64) -> Budget {
        Budget {
            category_id,
            period,
            amount_minor,
            currency: eur(),
        }
    }

    fn spent(category_id: i64, period: Period, amount_minor: i64) -> Spend {
        Spend {
            category_id,
            period,
            amount_minor,
        }
    }

    /// Food → Groceries, Restaurants; Transport stands alone.
    fn tree() -> Vec<Category> {
        vec![
            category(1, "Food", None),
            category(2, "Groceries", Some(1)),
            category(3, "Restaurants", Some(1)),
            category(4, "Transport", None),
        ]
    }

    fn view(
        categories: &[Category],
        budgets: &[Budget],
        spend: &[Spend],
        period: Period,
        rollover: bool,
    ) -> BudgetView {
        projected(categories, budgets, spend, &[], period, rollover)
    }

    fn projected(
        categories: &[Category],
        budgets: &[Budget],
        spend: &[Spend],
        projection: &[Spend],
        period: Period,
        rollover: bool,
    ) -> BudgetView {
        super::view(
            categories,
            budgets,
            spend,
            projection,
            period,
            eur(),
            rollover,
        )
        .expect("a readable view")
    }

    fn line(view: &BudgetView, category_id: i64) -> &BudgetLine {
        view.lines
            .iter()
            .find(|line| line.category_id == category_id)
            .unwrap_or_else(|| panic!("a line for category {category_id}"))
    }

    #[test]
    fn a_period_is_the_year_and_month_a_client_asks_for() {
        assert_eq!(period("2026-12").as_key(), "2026-12");
        assert_eq!(period("2026-12").next().as_key(), "2027-01");
        assert_eq!(period("2026-01").months_to(period("2026-12")), 12);
        assert_eq!(period("2026-03").months_to(period("2026-01")), -1);
        assert_eq!(
            period("2026-01").first_day(),
            NaiveDate::from_ymd_opt(2026, 1, 1).expect("a date")
        );

        for refused in ["2026-13", "2026-1", "26-12", "2026", "2026-12-01", ""] {
            assert_eq!(
                Period::parse(refused).unwrap_err().field,
                "period",
                "`{refused}` is not a period"
            );
        }
    }

    #[test]
    fn the_month_of_a_day_is_its_period() {
        let day = NaiveDate::from_ymd_opt(2026, 2, 17).expect("a date");

        assert_eq!(Period::of(day).as_key(), "2026-02");
    }

    #[test]
    fn the_month_before_a_period_and_the_last_day_it_holds() {
        assert_eq!(period("2026-01").previous().as_key(), "2025-12");
        assert_eq!(period("2026-12").previous().as_key(), "2026-11");
        assert_eq!(period("2026-03").months_to(period("2026-05")), 3);
        assert_eq!(
            period("2026-02").last_day(),
            NaiveDate::from_ymd_opt(2026, 2, 28).expect("a date")
        );
        assert_eq!(
            period("2028-02").last_day(),
            NaiveDate::from_ymd_opt(2028, 2, 29).expect("a leap year's date")
        );
    }

    #[test]
    fn a_parent_total_is_the_sum_of_its_children() {
        let december = period("2026-12");
        let budgets = [budget(2, december, 10_000), budget(3, december, 5_000)];

        let view = view(&tree(), &budgets, &[], december, false);

        assert_eq!(line(&view, 1).budget_minor, Some(15_000));
        assert_eq!(line(&view, 2).budget_minor, Some(10_000));
        assert_eq!(line(&view, 4).budget_minor, None);
    }

    #[test]
    fn a_leaf_keeps_its_own_budget_and_a_parent_ignores_one_it_cannot_own() {
        let december = period("2026-12");
        let budgets = [budget(1, december, 99_999), budget(2, december, 10_000)];

        let view = view(&tree(), &budgets, &[], december, false);

        // The parent total is the sum of its children, so a stored parent row never shows.
        assert_eq!(line(&view, 1).budget_minor, Some(10_000));
        assert_eq!(line(&view, 3).budget_minor, None);
    }

    #[test]
    fn a_budget_of_another_month_is_not_this_month_s() {
        let budgets = [budget(2, period("2026-11"), 10_000)];

        let view = view(&tree(), &budgets, &[], period("2026-12"), false);

        assert_eq!(line(&view, 2).budget_minor, None);
        assert_eq!(line(&view, 1).budget_minor, None);
    }

    #[test]
    fn spend_adds_a_category_and_every_category_below_it() {
        let december = period("2026-12");
        let budgets = [budget(2, december, 10_000), budget(3, december, 5_000)];
        let spend = [
            spent(2, december, 3_000),
            spent(1, december, 1_000),
            spent(3, december, 1_000),
        ];

        let view = view(&tree(), &budgets, &spend, december, false);

        assert_eq!(line(&view, 2).spent_minor, 3_000);
        assert_eq!(line(&view, 1).spent_minor, 5_000);
        assert_eq!(line(&view, 4).spent_minor, 0);
        assert_eq!(line(&view, 2).remaining_minor, Some(7_000));
        assert_eq!(line(&view, 1).remaining_minor, Some(10_000));
    }

    #[test]
    fn a_category_without_a_budget_for_the_month_has_no_remaining_target() {
        let december = period("2026-12");
        let spend = [spent(4, december, 2_500)];

        let view = view(&tree(), &[], &spend, december, false);

        assert_eq!(line(&view, 4).budget_minor, None);
        assert_eq!(line(&view, 4).spent_minor, 2_500);
        assert_eq!(line(&view, 4).remaining_minor, None);
    }

    #[test]
    fn surplus_carries_into_the_next_month_and_overspend_does_not() {
        let january = period("2026-01");
        let february = period("2026-02");
        let budgets = [
            budget(2, january, 10_000),
            budget(2, february, 10_000),
            budget(3, january, 5_000),
            budget(3, february, 5_000),
        ];
        let spend = [spent(2, january, 4_000), spent(3, january, 9_000)];

        let view = view(&tree(), &budgets, &spend, february, true);

        // Groceries kept 6000 of January's 10000. Restaurants overspent January, so the 4000 it
        // went past ate into what the parent pooled: Food carries 2000, not 6000.
        assert_eq!(line(&view, 2).carry_minor, 6_000);
        assert_eq!(line(&view, 3).carry_minor, 0);
        assert_eq!(line(&view, 1).carry_minor, 2_000);
        assert_eq!(line(&view, 2).remaining_minor, Some(16_000));
        assert_eq!(line(&view, 1).remaining_minor, Some(17_000));
    }

    #[test]
    fn a_parent_carry_pays_for_spend_booked_on_the_parent_itself() {
        let january = period("2026-01");
        let february = period("2026-02");
        let budgets = [budget(2, january, 10_000), budget(2, february, 10_000)];
        let spend = [spent(1, january, 4_000)];

        let view = view(&tree(), &budgets, &spend, february, true);

        assert_eq!(line(&view, 1).carry_minor, 6_000);
        assert_eq!(line(&view, 2).carry_minor, 10_000);
    }

    #[test]
    fn the_toggle_shows_the_carry_without_changing_a_budget() {
        let january = period("2026-01");
        let february = period("2026-02");
        let budgets = [budget(2, january, 10_000), budget(2, february, 10_000)];
        let spend = [spent(2, january, 4_000)];

        let shown = view(&tree(), &budgets, &spend, february, true);
        let hidden = view(&tree(), &budgets, &spend, february, false);

        assert_eq!(line(&shown, 2).carry_minor, 6_000);
        assert_eq!(line(&hidden, 2).carry_minor, 0);
        assert_eq!(line(&hidden, 2).budget_minor, Some(10_000));
        assert_eq!(line(&hidden, 2).remaining_minor, Some(10_000));
        assert_eq!(budgets[1].amount_minor, 10_000);
    }

    #[test]
    fn the_carry_runs_through_a_month_without_a_budget() {
        let budgets = [budget(2, period("2026-01"), 10_000)];
        let spend = [spent(2, period("2026-02"), 3_000)];

        let view = view(&tree(), &budgets, &spend, period("2026-03"), true);

        // January left 10000; February's spend ate 3000 of it with no budget of its own.
        assert_eq!(line(&view, 2).carry_minor, 7_000);
        assert_eq!(line(&view, 2).budget_minor, None);
    }

    #[test]
    fn a_month_before_the_first_budget_carries_nothing() {
        let budgets = [budget(2, period("2027-01"), 10_000)];

        let view = view(&tree(), &budgets, &[], period("2026-12"), true);

        assert!(view.lines.iter().all(|line| line.carry_minor == 0));
        assert_eq!(line(&view, 2).budget_minor, None);
    }

    #[test]
    fn a_cycle_between_stored_categories_is_refused() {
        let cycle = [
            category(1, "Food", Some(2)),
            category(2, "Groceries", Some(1)),
        ];

        let error = super::view(&cycle, &[], &[], &[], period("2026-12"), eur(), false)
            .expect_err("a cycle cannot be totalled");

        assert_eq!(error.field, "category_id");
    }

    #[test]
    fn a_total_too_large_to_add_up_is_refused() {
        let december = period("2026-12");
        let budgets = [budget(2, december, i64::MAX), budget(3, december, 1)];

        let error = super::view(&tree(), &budgets, &[], &[], december, eur(), false)
            .expect_err("a parent total past i64 cannot be shown");

        assert_eq!(error.field, "amount_minor");
    }

    #[test]
    fn a_budget_amount_is_zero_or_positive() {
        let december = period("2026-12");
        let zero = NewBudget {
            category_id: 2,
            period: december,
            amount_minor: 0,
            currency: eur(),
        };

        assert!(zero.clone().validate().is_ok());
        assert_eq!(
            NewBudget {
                amount_minor: -1,
                ..zero
            }
            .validate()
            .unwrap_err()
            .field,
            "amount_minor"
        );
    }

    #[test]
    fn a_period_ends_on_the_last_day_of_its_month() {
        for (key, last) in [
            ("2026-12", (2026, 12, 31)),
            ("2027-02", (2027, 2, 28)),
            ("2028-02", (2028, 2, 29)),
        ] {
            assert_eq!(
                period(key).last_day(),
                NaiveDate::from_ymd_opt(last.0, last.1, last.2).expect("a date")
            );
        }
    }

    #[test]
    fn a_projection_counts_as_committed_spend_against_the_budget() {
        let december = period("2026-12");
        let budgets = [budget(2, december, 10_000)];
        let spend = [spent(2, december, 3_000)];
        let projection = [spent(2, december, 2_000)];

        let view = projected(&tree(), &budgets, &spend, &projection, december, false);

        assert_eq!(line(&view, 2).spent_minor, 3_000);
        assert_eq!(line(&view, 2).projected_minor, 2_000);
        assert_eq!(line(&view, 2).committed_minor, 5_000);
        assert_eq!(line(&view, 2).remaining_minor, Some(5_000));
    }

    #[test]
    fn a_parent_commits_what_its_children_project() {
        let december = period("2026-12");
        let projection = [spent(2, december, 2_000), spent(3, december, 1_500)];

        let view = projected(&tree(), &[], &[], &projection, december, false);

        assert_eq!(line(&view, 1).projected_minor, 3_500);
        assert_eq!(line(&view, 1).committed_minor, 3_500);
        assert_eq!(line(&view, 4).committed_minor, 0);
        assert_eq!(line(&view, 1).remaining_minor, None);
    }

    #[test]
    fn a_category_without_a_target_still_shows_what_it_commits() {
        let december = period("2026-12");
        let projection = [spent(4, december, 2_000)];

        let view = projected(&tree(), &[], &[], &projection, december, false);

        assert_eq!(line(&view, 4).committed_minor, 2_000);
        assert_eq!(line(&view, 4).budget_minor, None);
        assert_eq!(line(&view, 4).remaining_minor, None);
    }

    #[test]
    fn the_carry_comes_from_actual_spend_only() {
        let january = period("2026-01");
        let february = period("2026-02");
        let budgets = [budget(2, january, 10_000), budget(2, february, 10_000)];
        let spend = [spent(2, january, 4_000)];
        let projection = [spent(2, january, 1_000), spent(2, february, 2_000)];

        let view = projected(&tree(), &budgets, &spend, &projection, february, true);

        // January kept 6000 because it spent 4000; the rule it did not post never spent the carry.
        assert_eq!(line(&view, 2).carry_minor, 6_000);
        assert_eq!(line(&view, 2).committed_minor, 2_000);
        assert_eq!(line(&view, 2).remaining_minor, Some(14_000));
    }
}
