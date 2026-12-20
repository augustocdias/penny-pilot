//! Scheduled transactions (spec #25, GLOSSARY: scheduled transaction): a recurring rule that
//! projects upcoming spend against a budget. A rule is never posted: the projection is a view,
//! and the real transaction is entered by hand when the payment happens.

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use laravel_currency::Currency;
use serde::{Serialize, Serializer};

use crate::Violation;

/// How often a rule repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cadence {
    Daily,
    Weekly,
    Monthly,
    Yearly,
    Once,
}

impl Cadence {
    /// The code the `cadence` column and the JSON body share.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
            Self::Once => "once",
        }
    }

    /// Reads a stored or requested cadence. A code this version does not know is refused, so a
    /// hand-edited row cannot project on a rhythm nobody asked for.
    pub fn parse(code: &str) -> Result<Self, Violation> {
        match code {
            "daily" => Ok(Self::Daily),
            "weekly" => Ok(Self::Weekly),
            "monthly" => Ok(Self::Monthly),
            "yearly" => Ok(Self::Yearly),
            "once" => Ok(Self::Once),
            other => Err(Violation::new(
                "cadence",
                format!("Unknown cadence `{other}`."),
            )),
        }
    }
}

impl Serialize for Cadence {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// The full name of a day, the form the API takes and returns.
pub fn name_of(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "monday",
        Weekday::Tue => "tuesday",
        Weekday::Wed => "wednesday",
        Weekday::Thu => "thursday",
        Weekday::Fri => "friday",
        Weekday::Sat => "saturday",
        Weekday::Sun => "sunday",
    }
}

pub fn parse_weekday(name: &str) -> Result<Weekday, Violation> {
    match name {
        "monday" => Ok(Weekday::Mon),
        "tuesday" => Ok(Weekday::Tue),
        "wednesday" => Ok(Weekday::Wed),
        "thursday" => Ok(Weekday::Thu),
        "friday" => Ok(Weekday::Fri),
        "saturday" => Ok(Weekday::Sat),
        "sunday" => Ok(Weekday::Sun),
        other => Err(Violation::new(
            "day_of_week",
            format!("Unknown day of the week `{other}`."),
        )),
    }
}

/// A requested scheduled transaction, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRule {
    pub amount_minor: i64,
    pub currency: Currency,
    pub category_id: i64,
    pub cadence: Cadence,
    /// How many days, weeks, months or years pass between two occurrences.
    pub interval: i64,
    /// The day a weekly rule repeats on. A monthly, yearly, daily or one-off rule has none.
    pub day_of_week: Option<Weekday>,
    /// The day a monthly or yearly rule keeps, so a short month does not move it for good.
    pub day_of_month: Option<u32>,
    /// The first occurrence. It never moves: a rule is never posted, so nothing advances it.
    pub next_date: NaiveDate,
}

impl NewRule {
    /// Checks every rule a request can break without reading the database. `day_of_month`
    /// defaults to the next date's own day, so a client only names it to keep an anchor a short
    /// month would otherwise lose (the 31st through February).
    pub fn validate(self) -> Result<Self, Violation> {
        if self.amount_minor <= 0 {
            return Err(Violation::new(
                "amount_minor",
                "A scheduled amount is positive minor units.",
            ));
        }

        // Bounded so a stored interval always steps far enough ahead to terminate a projection.
        if !(1..=MAX_INTERVAL).contains(&self.interval) {
            return Err(Violation::new(
                "interval",
                format!("A rule repeats every 1 to {MAX_INTERVAL} periods."),
            ));
        }

        match self.cadence {
            Cadence::Weekly => {
                if self.day_of_month.is_some() {
                    return Err(Violation::new(
                        "day_of_month",
                        "A weekly rule has no day of the month.",
                    ));
                }

                let asked = self.day_of_week.ok_or_else(|| {
                    Violation::new(
                        "day_of_week",
                        "A weekly rule names the day of the week it repeats on.",
                    )
                })?;
                let next = self.next_date.weekday();
                if asked != next {
                    return Err(Violation::new(
                        "day_of_week",
                        format!(
                            "The next date {} is a {}, not a {}.",
                            self.next_date,
                            name_of(next),
                            name_of(asked)
                        ),
                    ));
                }

                Ok(self)
            }
            Cadence::Monthly | Cadence::Yearly => {
                if self.day_of_week.is_some() {
                    return Err(Violation::new(
                        "day_of_week",
                        "Only a weekly rule names a day of the week.",
                    ));
                }

                let month = self.next_date.month();
                let year = self.next_date.year();
                let day = self.day_of_month.unwrap_or(self.next_date.day());
                if !(1..=31).contains(&day) {
                    return Err(Violation::new(
                        "day_of_month",
                        "A monthly rule repeats on a day from 1 to 31.",
                    ));
                }

                // A short month holds the anchor on its own last day, so February may stand in
                // for the 31st without losing it.
                if day.min(last_day_of(year, month).day()) != self.next_date.day() {
                    return Err(Violation::new(
                        "day_of_month",
                        format!(
                            "The next date {} is not day {day} of its month.",
                            self.next_date
                        ),
                    ));
                }

                Ok(Self {
                    day_of_month: Some(day),
                    ..self
                })
            }
            Cadence::Daily | Cadence::Once => {
                if self.day_of_week.is_some() {
                    return Err(Violation::new(
                        "day_of_week",
                        "Only a weekly rule names a day of the week.",
                    ));
                }

                if self.day_of_month.is_some() {
                    return Err(Violation::new(
                        "day_of_month",
                        "Only a monthly or yearly rule keeps a day of the month.",
                    ));
                }

                Ok(self)
            }
        }
    }

    pub fn into_rule(self, id: i64) -> Rule {
        Rule {
            id,
            amount_minor: self.amount_minor,
            currency: self.currency,
            category_id: self.category_id,
            cadence: self.cadence,
            interval: self.interval,
            day_of_month: self.day_of_month,
            next_date: self.next_date,
        }
    }
}

/// A stored recurring rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: i64,
    pub amount_minor: i64,
    pub currency: Currency,
    pub category_id: i64,
    pub cadence: Cadence,
    pub interval: i64,
    pub day_of_month: Option<u32>,
    pub next_date: NaiveDate,
}

impl Rule {
    /// The weekday a weekly rule repeats on. It is the next date's own, so the anchor has one
    /// source instead of a column that could disagree with it.
    pub fn day_of_week(&self) -> Option<Weekday> {
        (self.cadence == Cadence::Weekly).then(|| self.next_date.weekday())
    }
}

impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let mut rule = serializer.serialize_struct("Rule", 9)?;
        rule.serialize_field("id", &self.id)?;
        rule.serialize_field("amount_minor", &self.amount_minor)?;
        rule.serialize_field("currency", &self.currency)?;
        rule.serialize_field("category_id", &self.category_id)?;
        rule.serialize_field("cadence", &self.cadence)?;
        rule.serialize_field("interval", &self.interval)?;
        rule.serialize_field("day_of_week", &self.day_of_week().map(name_of))?;
        rule.serialize_field("day_of_month", &self.day_of_month)?;
        rule.serialize_field("next_date", &self.next_date)?;

        rule.end()
    }
}

/// The last day of a month, so a projection can clamp an anchor day and bound a range.
fn last_day_of(year: i32, month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.pred_opt())
        .expect("every month has a last day")
}

/// Reads the `YYYY-MM-DD` date a client sends, named by the field it belongs to.
pub fn parse_date(field: &'static str, text: &str) -> Result<NaiveDate, Violation> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|_| Violation::new(field, "A date is `YYYY-MM-DD`."))
}

/// Every date the rules project over a range, in date order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Upcoming {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub currency: Option<Currency>,
    pub occurrences: Vec<Occurrence>,
}

/// One date a rule projects. A budget counts it as committed spend for the month it falls in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Occurrence {
    pub rule_id: i64,
    pub category_id: i64,
    pub currency: Currency,
    pub amount_minor: i64,
    pub due_on: NaiveDate,
}

/// The dates every rule projects from `from` through `to`, both ends included, oldest first.
/// Nothing is written: the list is what the rules would cost, and the real transactions are
/// entered by hand when they happen.
pub fn upcoming(
    rules: &[Rule],
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<Occurrence>, Violation> {
    if to < from {
        return Err(Violation::new(
            "to",
            "The last day of an upcoming list is on or after its first.",
        ));
    }

    let mut occurrences = Vec::new();
    for rule in rules {
        let Some(mut date) = rule.first_on_or_after(from)? else {
            continue;
        };

        while date <= to {
            // A request for centuries of daily rules would fill memory with a list nobody reads.
            if occurrences.len() == MAX_OCCURRENCES {
                return Err(Violation::new(
                    "to",
                    format!(
                        "A range projects more than {MAX_OCCURRENCES} dates; ask for a shorter one."
                    ),
                ));
            }

            occurrences.push(Occurrence {
                rule_id: rule.id,
                category_id: rule.category_id,
                currency: rule.currency,
                amount_minor: rule.amount_minor,
                due_on: date,
            });

            let Some(next) = rule.following(date)? else {
                break;
            };
            date = next;
        }
    }

    occurrences.sort_by_key(|occurrence| (occurrence.due_on, occurrence.rule_id));

    Ok(occurrences)
}

/// The most periods one step of a rule may span, so an interval a clock can step through is the
/// only one stored.
const MAX_INTERVAL: i64 = 1_000;

/// How many dates one request may project. A guard against a list that would exhaust memory, not
/// a product limit: a month of daily rules stays far below it.
const MAX_OCCURRENCES: usize = 100_000;

impl Rule {
    /// The first occurrence on or after `from`, or none when the rule has ended before it.
    fn first_on_or_after(&self, from: NaiveDate) -> Result<Option<NaiveDate>, Violation> {
        let mut date = self.next_date;

        // A daily or weekly rule jumps the whole intervals behind `from` in one step, so a range
        // centuries after the next date costs nothing.
        if date < from
            && let Some(step) = day_step(self.cadence, self.interval)
            && let Some(landed) = add_days(date, (from - date).num_days() / step * step)
        {
            date = landed;
        }

        while date < from {
            let Some(next) = self.following(date)? else {
                return Ok(None);
            };
            date = next;
        }

        Ok(Some(date))
    }

    /// The occurrence after `from`, or none when the rule repeats no further.
    fn following(&self, from: NaiveDate) -> Result<Option<NaiveDate>, Violation> {
        let next = match self.cadence {
            Cadence::Once => return Ok(None),
            Cadence::Daily | Cadence::Weekly => {
                day_step(self.cadence, self.interval).and_then(|days| add_days(from, days))
            }
            Cadence::Monthly => add_months(from, self.interval, self.day_of_month),
            // A yearly rule keeps its anchor too, so 29 February lands on the 28th of a common
            // year and returns to the 29th in a leap one.
            Cadence::Yearly => self
                .interval
                .checked_mul(12)
                .and_then(|months| add_months(from, months, self.day_of_month)),
        };

        next.map(Some).ok_or_else(too_far)
    }
}

/// How many days one step of a daily or weekly rule spans; no other cadence steps by days.
fn day_step(cadence: Cadence, interval: i64) -> Option<i64> {
    match cadence {
        Cadence::Daily => Some(interval),
        Cadence::Weekly => interval.checked_mul(7),
        Cadence::Monthly | Cadence::Yearly | Cadence::Once => None,
    }
}

fn add_days(date: NaiveDate, days: i64) -> Option<NaiveDate> {
    u64::try_from(days)
        .ok()
        .and_then(|days| date.checked_add_days(Days::new(days)))
}

/// Adds whole months, keeping `anchor` as the day where the month is long enough and its last
/// day where it is not.
fn add_months(date: NaiveDate, months: i64, anchor: Option<u32>) -> Option<NaiveDate> {
    let shifted = date.checked_add_months(Months::new(u32::try_from(months).ok()?))?;
    let day = anchor
        .unwrap_or(shifted.day())
        .min(last_day_of(shifted.year(), shifted.month()).day());

    shifted.with_day(day)
}

fn too_far() -> Violation {
    Violation::new("to", "The requested range is too far ahead to project.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("a date")
    }

    fn eur() -> Currency {
        Currency::of("EUR").expect("EUR is a currency")
    }

    fn rule(cadence: Cadence, next_date: NaiveDate) -> NewRule {
        NewRule {
            amount_minor: 5_000,
            currency: eur(),
            category_id: 2,
            cadence,
            interval: 1,
            day_of_week: None,
            day_of_month: None,
            next_date,
        }
    }

    fn stored(
        cadence: Cadence,
        interval: i64,
        day_of_month: Option<u32>,
        next_date: NaiveDate,
    ) -> Rule {
        Rule {
            id: 1,
            amount_minor: 2_500,
            currency: eur(),
            category_id: 2,
            cadence,
            interval,
            day_of_month,
            next_date,
        }
    }

    fn due_dates(occurrences: &[Occurrence]) -> Vec<NaiveDate> {
        occurrences
            .iter()
            .map(|occurrence| occurrence.due_on)
            .collect()
    }

    #[test]
    fn a_cadence_reads_back_what_it_wrote_and_an_unknown_one_is_refused() {
        for cadence in [
            Cadence::Daily,
            Cadence::Weekly,
            Cadence::Monthly,
            Cadence::Yearly,
            Cadence::Once,
        ] {
            assert_eq!(
                Cadence::parse(cadence.as_str()).expect("a known cadence"),
                cadence
            );
        }

        assert_eq!(Cadence::parse("hourly").unwrap_err().field, "cadence");
    }

    #[test]
    fn a_weekday_is_named_in_full() {
        for (name, weekday) in [
            ("monday", Weekday::Mon),
            ("tuesday", Weekday::Tue),
            ("wednesday", Weekday::Wed),
            ("thursday", Weekday::Thu),
            ("friday", Weekday::Fri),
            ("saturday", Weekday::Sat),
            ("sunday", Weekday::Sun),
        ] {
            assert_eq!(parse_weekday(name).expect("a weekday"), weekday);
            assert_eq!(name_of(weekday), name);
        }

        assert_eq!(parse_weekday("Mon").unwrap_err().field, "day_of_week");
    }

    #[test]
    fn a_rule_repeats_at_least_once_per_interval() {
        for interval in [0, -1, 1_001] {
            let rule = NewRule {
                interval,
                ..rule(Cadence::Daily, date(2026, 12, 1))
            };

            assert_eq!(rule.validate().unwrap_err().field, "interval");
        }
    }

    #[test]
    fn a_rule_amount_is_positive() {
        for amount_minor in [0, -1] {
            let rule = NewRule {
                amount_minor,
                ..rule(Cadence::Daily, date(2026, 12, 1))
            };

            assert_eq!(rule.validate().unwrap_err().field, "amount_minor");
        }
    }

    #[test]
    fn a_weekly_rule_names_the_weekday_of_its_next_date() {
        let monday = date(2026, 12, 7);
        assert_eq!(monday.weekday(), Weekday::Mon);

        let asked = NewRule {
            day_of_week: Some(Weekday::Mon),
            ..rule(Cadence::Weekly, monday)
        };
        let refused = NewRule {
            day_of_week: Some(Weekday::Tue),
            ..rule(Cadence::Weekly, monday)
        };
        let unnamed = rule(Cadence::Weekly, monday);

        assert_eq!(
            asked.validate().expect("a weekly rule").day_of_week,
            Some(Weekday::Mon)
        );
        assert_eq!(refused.validate().unwrap_err().field, "day_of_week");
        assert_eq!(unnamed.validate().unwrap_err().field, "day_of_week");
    }

    #[test]
    fn a_monthly_rule_keeps_the_day_of_the_month_it_names() {
        let asked = NewRule {
            day_of_month: Some(31),
            ..rule(Cadence::Monthly, date(2027, 1, 31))
        };
        let defaulted = rule(Cadence::Monthly, date(2026, 12, 5));
        let refused = NewRule {
            day_of_month: Some(15),
            ..rule(Cadence::Monthly, date(2026, 12, 5))
        };
        let impossible = NewRule {
            day_of_month: Some(32),
            ..rule(Cadence::Monthly, date(2026, 12, 5))
        };

        assert_eq!(
            asked.validate().expect("a monthly rule").day_of_month,
            Some(31)
        );
        assert_eq!(
            defaulted.validate().expect("a monthly rule").day_of_month,
            Some(5)
        );
        assert_eq!(refused.validate().unwrap_err().field, "day_of_month");
        assert_eq!(impossible.validate().unwrap_err().field, "day_of_month");
    }

    #[test]
    fn a_monthly_rule_on_the_last_day_of_a_short_month_keeps_its_anchor() {
        let february = NewRule {
            day_of_month: Some(31),
            ..rule(Cadence::Monthly, date(2027, 2, 28))
        };

        assert_eq!(
            february
                .validate()
                .expect("a clamped monthly rule")
                .day_of_month,
            Some(31)
        );
    }

    #[test]
    fn a_daily_or_once_rule_carries_no_day_anchor() {
        for cadence in [Cadence::Daily, Cadence::Once] {
            let with_weekday = NewRule {
                day_of_week: Some(Weekday::Mon),
                ..rule(cadence, date(2026, 12, 7))
            };
            let with_month_day = NewRule {
                day_of_month: Some(7),
                ..rule(cadence, date(2026, 12, 7))
            };

            assert_eq!(
                with_weekday.validate().unwrap_err().field,
                "day_of_week",
                "a {cadence:?} rule has no day of the week"
            );
            assert_eq!(
                with_month_day.validate().unwrap_err().field,
                "day_of_month",
                "a {cadence:?} rule has no day of the month"
            );
        }
    }

    #[test]
    fn a_yearly_rule_names_no_weekday_and_may_keep_a_day_of_the_month() {
        let with_weekday = NewRule {
            day_of_week: Some(Weekday::Mon),
            ..rule(Cadence::Yearly, date(2028, 2, 29))
        };
        let kept = NewRule {
            day_of_month: Some(29),
            ..rule(Cadence::Yearly, date(2029, 2, 28))
        };

        assert_eq!(with_weekday.validate().unwrap_err().field, "day_of_week");
        assert_eq!(
            kept.validate().expect("a clamped yearly rule").day_of_month,
            Some(29)
        );
    }

    #[test]
    fn a_daily_rule_projects_every_interval_of_days_including_both_ends() {
        let daily = stored(Cadence::Daily, 2, None, date(2026, 12, 1));

        let occurrences = upcoming(&[daily], date(2026, 12, 1), date(2026, 12, 5)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2026, 12, 1), date(2026, 12, 3), date(2026, 12, 5)]
        );
        assert_eq!(occurrences[0].amount_minor, 2_500);
        assert_eq!(occurrences[0].category_id, 2);
        assert_eq!(occurrences[0].rule_id, 1);
    }

    #[test]
    fn a_weekly_rule_keeps_its_weekday_across_its_interval() {
        let weekly = stored(Cadence::Weekly, 2, None, date(2026, 12, 7));

        let occurrences = upcoming(&[weekly], date(2026, 12, 7), date(2027, 1, 4)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2026, 12, 7), date(2026, 12, 21), date(2027, 1, 4)]
        );
    }

    #[test]
    fn a_monthly_rule_keeps_its_anchor_through_a_short_month() {
        let monthly = stored(Cadence::Monthly, 1, Some(31), date(2027, 1, 31));

        let occurrences =
            upcoming(&[monthly], date(2027, 1, 31), date(2027, 3, 31)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2027, 1, 31), date(2027, 2, 28), date(2027, 3, 31)]
        );
    }

    #[test]
    fn a_yearly_rule_projects_once_a_year_on_its_month_and_day() {
        let yearly = stored(Cadence::Yearly, 1, None, date(2026, 12, 25));

        let occurrences =
            upcoming(&[yearly], date(2026, 12, 25), date(2028, 12, 24)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2026, 12, 25), date(2027, 12, 25)]
        );
    }

    #[test]
    fn a_yearly_rule_on_a_leap_day_lands_on_the_28th_of_a_common_year() {
        let yearly = stored(Cadence::Yearly, 1, Some(29), date(2028, 2, 29));

        let occurrences =
            upcoming(&[yearly], date(2028, 2, 29), date(2032, 12, 31)).expect("a list");

        // A common year holds the day on its last: 2029, 2030 and 2031 answer the 28th, and
        // 2032 has a 29th again.
        assert_eq!(
            due_dates(&occurrences),
            [
                date(2028, 2, 29),
                date(2029, 2, 28),
                date(2030, 2, 28),
                date(2031, 2, 28),
                date(2032, 2, 29),
            ]
        );
    }

    #[test]
    fn a_one_off_rule_projects_its_next_date_only() {
        let once = stored(Cadence::Once, 1, None, date(2026, 12, 25));

        let occurrences = upcoming(&[once], date(2026, 12, 1), date(2027, 12, 31)).expect("a list");

        assert_eq!(due_dates(&occurrences), [date(2026, 12, 25)]);
    }

    #[test]
    fn a_range_that_ends_before_a_rule_starts_projects_nothing() {
        let monthly = stored(Cadence::Monthly, 1, Some(5), date(2027, 1, 5));

        let occurrences =
            upcoming(&[monthly], date(2026, 12, 1), date(2026, 12, 31)).expect("a list");

        assert!(occurrences.is_empty());
    }

    #[test]
    fn a_yearly_rule_keeps_its_anchor_after_advancing_to_a_clamped_date() {
        let yearly = stored(Cadence::Yearly, 1, Some(29), date(2029, 2, 28));

        let occurrences =
            upcoming(&[yearly], date(2031, 1, 1), date(2032, 12, 31)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2031, 2, 28), date(2032, 2, 29)]
        );
    }

    #[test]
    fn a_daily_rule_reaches_a_range_centuries_ahead() {
        let daily = stored(Cadence::Daily, 1, None, date(2000, 1, 1));

        let occurrences = upcoming(&[daily], date(2400, 1, 1), date(2400, 1, 2)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2400, 1, 1), date(2400, 1, 2)]
        );
    }

    #[test]
    fn a_rule_far_behind_the_range_starts_at_its_first_date_inside_it() {
        let daily = stored(Cadence::Daily, 1, None, date(2000, 1, 1));

        let occurrences = upcoming(&[daily], date(2026, 12, 1), date(2026, 12, 2)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2026, 12, 1), date(2026, 12, 2)]
        );
    }

    #[test]
    fn the_occurrences_of_several_rules_are_ordered_by_date() {
        let monthly = Rule {
            id: 9,
            next_date: date(2026, 12, 1),
            ..stored(Cadence::Monthly, 1, Some(1), date(2026, 12, 1))
        };
        let daily = stored(Cadence::Daily, 1, None, date(2026, 12, 2));

        let occurrences =
            upcoming(&[daily, monthly], date(2026, 12, 1), date(2026, 12, 2)).expect("a list");

        assert_eq!(
            due_dates(&occurrences),
            [date(2026, 12, 1), date(2026, 12, 2)]
        );
        assert_eq!(occurrences[0].rule_id, 9);
    }

    #[test]
    fn a_range_that_ends_before_it_starts_is_refused() {
        let error = upcoming(&[], date(2026, 12, 2), date(2026, 12, 1))
            .expect_err("a backwards range has no list");

        assert_eq!(error.field, "to");
    }

    #[test]
    fn a_range_that_projects_more_dates_than_a_response_can_hold_is_refused() {
        let daily = stored(Cadence::Daily, 1, None, date(2026, 1, 1));

        let error = upcoming(&[daily], date(2026, 1, 1), date(2326, 1, 1))
            .expect_err("three centuries of daily dates is no list");

        assert_eq!(error.field, "to");
    }

    #[test]
    fn a_month_of_daily_rules_stays_inside_the_guard() {
        let rules: Vec<Rule> = (1..=34)
            .map(|id| Rule {
                id,
                ..stored(Cadence::Daily, 1, None, date(2026, 12, 1))
            })
            .collect();

        let occurrences =
            upcoming(&rules, date(2026, 12, 1), date(2026, 12, 31)).expect("a month of dates");

        assert_eq!(occurrences.len(), 34 * 31);
    }
}
