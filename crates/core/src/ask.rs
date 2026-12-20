//! Plain-language questions (spec #25, ADR-0003): the reasoning model writes one of four
//! queries from the user's wording, the app answers it from recorded spend, and the model
//! composes what the user reads. Every answer stays in the currency its accounts hold.

use std::collections::{BTreeSet, HashMap};

use laravel_currency::Currency;
use serde::{Deserialize, Serialize};

use crate::Violation;
use crate::budgets::Period;
use crate::categories::Category;

/// The most months one question may read (spec #25: 12 calendar months).
pub const MAX_MONTHS: usize = 12;

/// One recorded expense in one currency: the category it was allocated to, absent when the
/// expense is uncategorized, and the month it falls in. This is what a question counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    pub currency: Currency,
    pub category_id: Option<i64>,
    pub period: Period,
    pub amount_minor: i64,
}

/// What a question asks for: a total, a category breakdown, a comparison with the month
/// before, or a projection of the month after the history it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Spend,
    ByCategory,
    MonthOverMonth,
    Forecast,
}

/// One question as the reasoning model writes it (ADR-0003). `from` and `to` name its months;
/// a comparison of one month with the one before names that month in both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub kind: Kind,
    pub from: Period,
    pub to: Period,
    #[serde(default)]
    pub category_id: Option<i64>,
}

impl Query {
    /// The months this question reads, in order and at most [`MAX_MONTHS`]. A comparison with
    /// the month before reads that month too, so `from` names nothing there.
    pub fn months(&self) -> Result<Vec<Period>, Violation> {
        if self.kind == Kind::MonthOverMonth {
            return Ok(vec![self.to.previous(), self.to]);
        }

        if self.to < self.from {
            return Err(Violation::new(
                "period",
                "A question ends before it starts.",
            ));
        }

        let count = self.from.months_to(self.to);
        if count > MAX_MONTHS as i32 {
            return Err(Violation::new(
                "period",
                format!("A question may read at most {MAX_MONTHS} months."),
            ));
        }

        let mut months = Vec::with_capacity(count as usize);
        let mut month = self.from;
        loop {
            months.push(month);
            if month == self.to {
                break;
            }
            month = month.next();
        }

        Ok(months)
    }
}

/// One month's expense in one currency, credited to one category: what a question counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyTotal {
    pub currency: Currency,
    pub amount_minor: i64,
}

/// One live category's spend over a question's months; a parent adds its children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryTotal {
    pub currency: Currency,
    pub category_id: i64,
    pub name: String,
    pub amount_minor: i64,
}

/// One currency's month against the month before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthChange {
    pub currency: Currency,
    pub month_minor: i64,
    pub previous_minor: i64,
    pub difference_minor: i64,
}

/// One currency's projection of the month after its history, as two separate numbers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyForecast {
    pub currency: Currency,
    /// The trailing three-month average.
    pub average_minor: i64,
    /// The least-squares trend, projected to the month after the history.
    pub trend_minor: i64,
}

/// One category's projection of the month after its history; a parent adds its children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryForecast {
    pub currency: Currency,
    pub category_id: i64,
    pub name: String,
    pub average_minor: i64,
    pub trend_minor: i64,
}

/// The data that answers a question, in the shape its kind shows (GLOSSARY: Forecast).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Data {
    Spend {
        from: Period,
        to: Period,
        totals: Vec<CurrencyTotal>,
    },
    ByCategory {
        from: Period,
        to: Period,
        lines: Vec<CategoryTotal>,
    },
    MonthOverMonth {
        month: Period,
        previous: Period,
        lines: Vec<MonthChange>,
    },
    Forecast {
        month: Period,
        totals: Vec<CurrencyForecast>,
        categories: Vec<CategoryForecast>,
    },
}

/// Answers `query` from the spend `records` hold, with `categories` naming the tree the lines
/// are totalled over and `currencies` every currency the household holds, so one that recorded
/// nothing still answers zero. A record on a soft-deleted category counts in its currency's
/// total; it names no line.
pub fn answer(
    query: &Query,
    records: &[Recorded],
    categories: &[Category],
    currencies: &[Currency],
) -> Result<Data, Violation> {
    let months = query.months()?;
    let mut spend = CurrencyMonths::default();

    for record in records
        .iter()
        .filter(|record| months.contains(&record.period))
    {
        spend.add(record, categories);
    }

    let currencies: Vec<Currency> = currencies
        .iter()
        .chain(spend.recorded())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    match query.kind {
        Kind::Spend => {
            let mut totals = Vec::with_capacity(currencies.len());
            for currency in &currencies {
                let amount_minor = match query.category_id {
                    Some(category_id) => spend.category(*currency, category_id, &months),
                    None => spend.currency(*currency, &months),
                };

                totals.push(CurrencyTotal {
                    currency: *currency,
                    amount_minor,
                });
            }

            Ok(Data::Spend {
                from: query.from,
                to: query.to,
                totals,
            })
        }
        Kind::ByCategory => {
            let mut lines = Vec::new();
            for currency in &currencies {
                for category in categories {
                    lines.push(CategoryTotal {
                        currency: *currency,
                        category_id: category.id,
                        name: category.name.clone(),
                        amount_minor: spend.category(*currency, category.id, &months),
                    });
                }
            }

            Ok(Data::ByCategory {
                from: query.from,
                to: query.to,
                lines,
            })
        }
        Kind::MonthOverMonth => {
            let month = query.to;
            let previous = month.previous();
            let mut lines = Vec::with_capacity(currencies.len());

            for currency in &currencies {
                let month_minor = spend.currency(*currency, &[month]);
                let previous_minor = spend.currency(*currency, &[previous]);

                lines.push(MonthChange {
                    currency: *currency,
                    month_minor,
                    previous_minor,
                    difference_minor: month_minor.saturating_sub(previous_minor),
                });
            }

            Ok(Data::MonthOverMonth {
                month,
                previous,
                lines,
            })
        }
        Kind::Forecast => {
            let mut totals = Vec::new();
            let mut lines = Vec::new();

            for currency in &currencies {
                let series: Vec<i64> = months
                    .iter()
                    .map(|month| spend.currency(*currency, &[*month]))
                    .collect();
                if let Some(projected) = projection(&series) {
                    totals.push(CurrencyForecast {
                        currency: *currency,
                        average_minor: projected.average_minor,
                        trend_minor: projected.trend_minor,
                    });
                }

                for category in categories {
                    let series: Vec<i64> = months
                        .iter()
                        .map(|month| spend.category(*currency, category.id, &[*month]))
                        .collect();
                    if let Some(projected) = projection(&series) {
                        lines.push(CategoryForecast {
                            currency: *currency,
                            category_id: category.id,
                            name: category.name.clone(),
                            average_minor: projected.average_minor,
                            trend_minor: projected.trend_minor,
                        });
                    }
                }
            }

            Ok(Data::Forecast {
                month: query.to.next(),
                totals,
                categories: lines,
            })
        }
    }
}

/// Spend as the questions count it: per currency and month, and per category with every
/// category above it added in.
#[derive(Default)]
struct CurrencyMonths {
    months: HashMap<(Currency, Period), i64>,
    categories: HashMap<(Currency, i64, Period), i64>,
}

impl CurrencyMonths {
    fn add(&mut self, record: &Recorded, categories: &[Category]) {
        *self
            .months
            .entry((record.currency, record.period))
            .or_default() += record.amount_minor;

        let Some(category_id) = record.category_id else {
            return;
        };

        // A parent totals what sits below it, so each record credits every category above it.
        let mut cursor = Some(category_id);
        let mut credited = Vec::new();
        while let Some(id) = cursor {
            if credited.contains(&id) {
                break;
            }
            credited.push(id);

            *self
                .categories
                .entry((record.currency, id, record.period))
                .or_default() += record.amount_minor;

            cursor = categories
                .iter()
                .find(|category| category.id == id)
                .and_then(|category| category.parent_id);
        }
    }

    fn currency(&self, currency: Currency, months: &[Period]) -> i64 {
        months
            .iter()
            .map(|month| {
                self.months
                    .get(&(currency, *month))
                    .copied()
                    .unwrap_or_default()
            })
            .sum()
    }

    fn category(&self, currency: Currency, category_id: i64, months: &[Period]) -> i64 {
        months
            .iter()
            .map(|month| {
                self.categories
                    .get(&(currency, category_id, *month))
                    .copied()
                    .unwrap_or_default()
            })
            .sum()
    }

    fn recorded(&self) -> impl Iterator<Item = &Currency> {
        self.months.keys().map(|(currency, _)| currency)
    }
}

/// A next-month projection: the trailing average and the trend, kept apart (GLOSSARY).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Projection {
    average_minor: i64,
    trend_minor: i64,
}

/// Projects the month after `series`. The average leans on the last three months; the trend is
/// a least-squares line through every month, evaluated one month past the last one.
///
/// limit: the line is solved in f64 minor units, which is exact below 2^53 per month; revisit
/// if an amount can pass 9 quadrillion minor units.
fn projection(series: &[i64]) -> Option<Projection> {
    let last = *series.last()?;
    let trailing = &series[series.len().saturating_sub(3)..];
    let average = trailing
        .iter()
        .map(|&amount| i128::from(amount))
        .sum::<i128>()
        / i128::try_from(trailing.len()).expect("a month count fits i128");

    let trend = if series.len() < 2 {
        last as f64
    } else {
        let count = series.len() as f64;
        let sum_x = count * (count - 1.0) / 2.0;
        let sum_y: f64 = series.iter().map(|&amount| amount as f64).sum();
        let sum_xy: f64 = series
            .iter()
            .enumerate()
            .map(|(month, &amount)| month as f64 * amount as f64)
            .sum();
        let sum_xx: f64 = (0..series.len()).map(|month| (month * month) as f64).sum();
        let slope = (count * sum_xy - sum_x * sum_y) / (count * sum_xx - sum_x * sum_x);
        let intercept = (sum_y - slope * sum_x) / count;

        intercept + slope * count
    };

    Some(Projection {
        average_minor: i64::try_from(average).unwrap_or(i64::MAX).max(0),
        trend_minor: trend.round().max(0.0) as i64,
    })
}

#[cfg(test)]
mod tests {
    use laravel_currency::Currency;

    use super::*;
    use crate::budgets::Period;
    use crate::categories::Category;

    fn period(key: &str) -> Period {
        Period::parse(key).expect("a period")
    }

    fn query(kind: Kind, from: &str, to: &str) -> Query {
        Query {
            kind,
            from: period(from),
            to: period(to),
            category_id: None,
        }
    }

    #[test]
    fn a_query_reads_the_shape_the_model_writes() {
        let read: Query = serde_json::from_str(
            r#"{"kind":"by_category","from":"2026-01","to":"2026-03","category_id":2}"#,
        )
        .expect("the query the model writes");

        assert_eq!(read.kind, Kind::ByCategory);
        assert_eq!(read.from, period("2026-01"));
        assert_eq!(read.to, period("2026-03"));
        assert_eq!(read.category_id, Some(2));

        assert_eq!(
            serde_json::to_value(&read).expect("the query as JSON"),
            serde_json::json!({
                "kind": "by_category",
                "from": "2026-01",
                "to": "2026-03",
                "category_id": 2
            })
        );
    }

    #[test]
    fn a_question_may_span_at_most_twelve_months() {
        let year = query(Kind::Spend, "2026-01", "2026-12");
        assert_eq!(year.months().expect("twelve months").len(), 12);

        let too_long = query(Kind::Spend, "2026-01", "2027-01");
        assert_eq!(
            too_long.months().expect_err("thirteen months").field,
            "period"
        );
    }

    #[test]
    fn a_period_that_ends_before_it_starts_is_refused() {
        let backwards = query(Kind::ByCategory, "2026-03", "2026-01");

        assert_eq!(
            backwards.months().expect_err("a backwards period").field,
            "period"
        );
    }

    #[test]
    fn a_month_over_month_question_reads_the_month_before_it() {
        let question = query(Kind::MonthOverMonth, "2026-05", "2026-05");

        assert_eq!(
            question.months().expect("two months"),
            [period("2026-04"), period("2026-05")]
        );
    }

    fn recorded(currency: Currency, category_id: i64, month: &str, amount_minor: i64) -> Recorded {
        Recorded {
            currency,
            category_id: Some(category_id),
            period: period(month),
            amount_minor,
        }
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

    fn eur() -> Currency {
        Currency::of("EUR").expect("EUR is a currency")
    }

    fn usd() -> Currency {
        Currency::of("USD").expect("USD is a currency")
    }

    #[test]
    fn no_history_projects_nothing() {
        assert_eq!(projection(&[]), None);
    }

    #[test]
    fn the_average_leans_on_the_last_three_months_and_the_trend_does_not() {
        let projected = projection(&[100, 200, 3_000, 3_000, 3_000]).expect("a projection");

        assert_eq!(projected.average_minor, 3_000);
        assert_eq!(projected.trend_minor, 4_440);
    }

    #[test]
    fn a_single_month_projects_itself() {
        let projected = projection(&[5_000]).expect("a projection");

        assert_eq!(projected.average_minor, 5_000);
        assert_eq!(projected.trend_minor, 5_000);
    }

    #[test]
    fn a_rising_series_projects_the_month_after_the_last() {
        let projected = projection(&[1_000, 2_000, 3_000]).expect("a projection");

        assert_eq!(projected.average_minor, 2_000);
        assert_eq!(projected.trend_minor, 4_000);
    }

    #[test]
    fn a_falling_series_never_projects_a_negative_amount() {
        let projected = projection(&[3_000, 2_000, 1_000]).expect("a projection");

        assert_eq!(projected.average_minor, 2_000);
        assert_eq!(projected.trend_minor, 0);
    }

    #[test]
    fn a_total_is_kept_per_currency() {
        let records = [
            recorded(eur(), 2, "2026-01", 1_000),
            recorded(eur(), 3, "2026-02", 2_000),
            recorded(usd(), 2, "2026-01", 5_000),
        ];

        let data = answer(
            &query(Kind::Spend, "2026-01", "2026-03"),
            &records,
            &tree(),
            &[eur(), usd()],
        )
        .expect("an answer");

        assert_eq!(
            data,
            Data::Spend {
                from: period("2026-01"),
                to: period("2026-03"),
                totals: vec![
                    CurrencyTotal {
                        currency: eur(),
                        amount_minor: 3_000,
                    },
                    CurrencyTotal {
                        currency: usd(),
                        amount_minor: 5_000,
                    },
                ],
            }
        );
    }

    #[test]
    fn a_currency_that_recorded_nothing_answers_zero() {
        let records = [recorded(eur(), 2, "2026-01", 1_000)];

        let data = answer(
            &query(Kind::Spend, "2026-01", "2026-01"),
            &records,
            &tree(),
            &[eur(), usd()],
        )
        .expect("an answer");

        assert_eq!(
            data,
            Data::Spend {
                from: period("2026-01"),
                to: period("2026-01"),
                totals: vec![
                    CurrencyTotal {
                        currency: eur(),
                        amount_minor: 1_000,
                    },
                    CurrencyTotal {
                        currency: usd(),
                        amount_minor: 0,
                    },
                ],
            }
        );
    }

    #[test]
    fn an_uncategorized_expense_spends_in_its_currency_but_names_no_line() {
        let records = [Recorded {
            category_id: None,
            ..recorded(eur(), 2, "2026-01", 700)
        }];

        let spend = answer(
            &query(Kind::Spend, "2026-01", "2026-01"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");
        let breakdown = answer(
            &query(Kind::ByCategory, "2026-01", "2026-01"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");

        assert_eq!(
            spend,
            Data::Spend {
                from: period("2026-01"),
                to: period("2026-01"),
                totals: vec![CurrencyTotal {
                    currency: eur(),
                    amount_minor: 700,
                }],
            }
        );
        assert_eq!(
            breakdown,
            Data::ByCategory {
                from: period("2026-01"),
                to: period("2026-01"),
                lines: vec![
                    line("Food", 1, 0),
                    line("Groceries", 2, 0),
                    line("Restaurants", 3, 0),
                    line("Transport", 4, 0),
                ],
            }
        );
    }

    #[test]
    fn a_question_counts_only_its_own_months() {
        let records = [
            recorded(eur(), 2, "2025-12", 9_000),
            recorded(eur(), 2, "2026-01", 1_000),
        ];

        let data = answer(
            &query(Kind::Spend, "2026-01", "2026-01"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");

        assert_eq!(
            data,
            Data::Spend {
                from: period("2026-01"),
                to: period("2026-01"),
                totals: vec![CurrencyTotal {
                    currency: eur(),
                    amount_minor: 1_000,
                }],
            }
        );
    }

    #[test]
    fn a_category_question_adds_the_categories_below_it() {
        let records = [
            recorded(eur(), 1, "2026-01", 500),
            recorded(eur(), 2, "2026-01", 1_000),
            recorded(eur(), 3, "2026-01", 2_000),
            recorded(eur(), 4, "2026-01", 500),
        ];
        let food = Query {
            category_id: Some(1),
            ..query(Kind::Spend, "2026-01", "2026-01")
        };

        let data = answer(&food, &records, &tree(), &[eur()]).expect("an answer");

        assert_eq!(
            data,
            Data::Spend {
                from: period("2026-01"),
                to: period("2026-01"),
                totals: vec![CurrencyTotal {
                    currency: eur(),
                    amount_minor: 3_500,
                }],
            }
        );
    }

    #[test]
    fn each_category_line_adds_the_categories_below_it() {
        let records = [
            recorded(eur(), 1, "2026-01", 500),
            recorded(eur(), 2, "2026-01", 1_000),
            recorded(eur(), 3, "2026-01", 2_000),
            recorded(eur(), 4, "2026-01", 500),
        ];

        let data = answer(
            &query(Kind::ByCategory, "2026-01", "2026-01"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");

        assert_eq!(
            data,
            Data::ByCategory {
                from: period("2026-01"),
                to: period("2026-01"),
                lines: vec![
                    line("Food", 1, 3_500),
                    line("Groceries", 2, 1_000),
                    line("Restaurants", 3, 2_000),
                    line("Transport", 4, 500),
                ],
            }
        );
    }

    fn line(name: &str, category_id: i64, amount_minor: i64) -> CategoryTotal {
        CategoryTotal {
            currency: eur(),
            category_id,
            name: name.to_owned(),
            amount_minor,
        }
    }

    #[test]
    fn month_over_month_reports_the_change_against_the_month_before() {
        let records = [
            recorded(eur(), 2, "2026-04", 4_000),
            recorded(eur(), 2, "2026-05", 5_000),
        ];

        let data = answer(
            &query(Kind::MonthOverMonth, "2026-05", "2026-05"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");

        assert_eq!(
            data,
            Data::MonthOverMonth {
                month: period("2026-05"),
                previous: period("2026-04"),
                lines: vec![MonthChange {
                    currency: eur(),
                    month_minor: 5_000,
                    previous_minor: 4_000,
                    difference_minor: 1_000,
                }],
            }
        );
    }

    #[test]
    fn a_forecast_keeps_the_average_and_the_trend_apart() {
        let records = [
            recorded(eur(), 2, "2026-01", 1_000),
            recorded(eur(), 2, "2026-02", 2_000),
            recorded(eur(), 2, "2026-03", 3_000),
        ];

        let data = answer(
            &query(Kind::Forecast, "2026-01", "2026-03"),
            &records,
            &tree(),
            &[eur()],
        )
        .expect("an answer");

        let forecast = match data {
            Data::Forecast {
                month,
                totals,
                categories,
            } => (month, totals, categories),
            other => panic!("a forecast, not {other:?}"),
        };

        assert_eq!(forecast.0, period("2026-04"));
        assert_eq!(
            forecast.1,
            vec![CurrencyForecast {
                currency: eur(),
                average_minor: 2_000,
                trend_minor: 4_000,
            }]
        );
        // Food holds everything Groceries recorded; Transport recorded nothing, so both of its
        // projections are zero.
        assert_eq!(
            forecast.2,
            vec![
                forecast_line("Food", 1, 2_000, 4_000),
                forecast_line("Groceries", 2, 2_000, 4_000),
                forecast_line("Restaurants", 3, 0, 0),
                forecast_line("Transport", 4, 0, 0),
            ]
        );
    }

    fn forecast_line(
        name: &str,
        category_id: i64,
        average_minor: i64,
        trend_minor: i64,
    ) -> CategoryForecast {
        CategoryForecast {
            currency: eur(),
            category_id,
            name: name.to_owned(),
            average_minor,
            trend_minor,
        }
    }
}
