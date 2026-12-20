//! The first run (spec #25): four steps walked in one fixed order. A step is done when its
//! own surface says so — a live account, a provider and a backup location saved in
//! `config.toml` — so the wizard keeps no state of its own and cannot drift from the app.

use serde::Serialize;

/// The four steps of the guided first run, in the order they are walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Accounts,
    Provider,
    Backup,
    /// Budgets and scheduled transactions; the first run finishes without them (#32, #33).
    Optional,
}

/// Every step, in walking order.
pub const STEPS: [Step; 4] = [Step::Accounts, Step::Provider, Step::Backup, Step::Optional];

impl Step {
    /// The code the API and the status share, so a client reads back the step it saw.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accounts => "accounts",
            Self::Provider => "provider",
            Self::Backup => "backup",
            Self::Optional => "optional",
        }
    }

    /// Whether the first run waits for this step before it finishes.
    pub fn is_required(self) -> bool {
        !matches!(self, Self::Optional)
    }
}

/// Where the first run stands with one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// The step's own surface is set up.
    Done,
    /// The first unfinished required step: the one the wizard asks for now.
    Current,
    /// A required step after the current one.
    Pending,
    /// A step the first run never waits for.
    Optional,
}

/// One step and where the first run stands with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StepStatus {
    pub step: Step,
    pub status: Status,
}

/// The four steps in order. Each required step before the first unfinished one is `Done`, the
/// first unfinished one is `Current`, the required steps after it are `Pending`, and the
/// optional step is always `Optional`, so it never holds up the first run.
pub fn progress(accounts: bool, provider: bool, backup: bool) -> Vec<StepStatus> {
    let done = [accounts, provider, backup];
    let current = done.iter().position(|done| !done);

    STEPS
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let status = if !step.is_required() {
                Status::Optional
            } else if current == Some(index) {
                Status::Current
            } else if done[index] {
                Status::Done
            } else {
                Status::Pending
            };

            StepStatus { step, status }
        })
        .collect()
}

/// Whether the first run is over: every required step is done.
pub fn complete(accounts: bool, provider: bool, backup: bool) -> bool {
    progress(accounts, provider, backup)
        .iter()
        .all(|step| matches!(step.status, Status::Done | Status::Optional))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One line per step, so a failure reads in the order a user walks it.
    fn walk(steps: &[StepStatus]) -> Vec<(&'static str, Status)> {
        steps
            .iter()
            .map(|step| (step.step.as_str(), step.status))
            .collect()
    }

    #[test]
    fn the_first_run_starts_at_accounts_and_keeps_the_four_steps_in_order() {
        let steps = progress(false, false, false);

        assert_eq!(
            walk(&steps),
            [
                ("accounts", Status::Current),
                ("provider", Status::Pending),
                ("backup", Status::Pending),
                ("optional", Status::Optional),
            ]
        );
        assert!(!complete(false, false, false));
    }

    #[test]
    fn each_finished_step_hands_the_wizard_the_next_one() {
        assert_eq!(
            walk(&progress(true, false, false)),
            [
                ("accounts", Status::Done),
                ("provider", Status::Current),
                ("backup", Status::Pending),
                ("optional", Status::Optional),
            ]
        );
        assert_eq!(
            walk(&progress(true, true, false)),
            [
                ("accounts", Status::Done),
                ("provider", Status::Done),
                ("backup", Status::Current),
                ("optional", Status::Optional),
            ]
        );
    }

    #[test]
    fn the_first_run_finishes_without_the_optional_step() {
        let steps = progress(true, true, true);

        assert_eq!(
            walk(&steps),
            [
                ("accounts", Status::Done),
                ("provider", Status::Done),
                ("backup", Status::Done),
                ("optional", Status::Optional),
            ]
        );
        assert!(complete(true, true, true));
    }

    #[test]
    fn an_earlier_step_stays_current_when_a_later_one_is_already_set() {
        let steps = progress(false, true, true);

        assert_eq!(
            walk(&steps),
            [
                ("accounts", Status::Current),
                ("provider", Status::Done),
                ("backup", Status::Done),
                ("optional", Status::Optional),
            ]
        );
        assert!(!complete(false, true, true));
    }

    #[test]
    fn the_optional_step_is_the_only_one_the_first_run_never_waits_for() {
        assert_eq!(
            STEPS.map(Step::as_str),
            ["accounts", "provider", "backup", "optional"]
        );
        assert!(!Step::Optional.is_required());
        assert!(STEPS[..3].iter().all(|step| step.is_required()));
    }
}
