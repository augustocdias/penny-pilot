//! The MCP tool surface and its trust model (ADR-0011). Every API operation is one tool, and
//! each tool is classified once, here, as `autonomous` (an agent may run it), `confirm` (a human
//! approves it in the app first) or `never` (omitted from the tool list, so no agent can call
//! it). The classification is static: it belongs to the operation, not to a request.

/// How long a natural-key match catches a replay of a write that carried no client key
/// (ADR-0011).
pub const REPLAY_WINDOW_SECONDS: i64 = 24 * 60 * 60;

/// What an agent may do with one tool, fixed at design time (ADR-0011).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Runs silently.
    Autonomous,
    /// Lands in the approval queue; a human approves it before it runs.
    Confirm,
    /// Absent from the tool list.
    Never,
}

impl Trust {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Autonomous => "autonomous",
            Self::Confirm => "confirm",
            Self::Never => "never",
        }
    }
}

/// One MCP tool: the API operation it mirrors, its description, its trust level and whether it
/// changes anything.
#[derive(Debug, Clone, Copy)]
pub struct Tool {
    /// `<resource>.<operation>`, mirroring the REST route it stands for.
    pub name: &'static str,
    pub description: &'static str,
    pub trust: Trust,
    /// What the MCP `readOnlyHint` annotation announces.
    pub read_only: bool,
}

/// The whole surface, one tool per API operation (ADR-0004). A new route adds its tool here.
///
/// Deletes that would destroy history are `never` rather than `confirm`: an account carries the
/// transactions that name it, and ADR-0011 refuses destructive operations to agents outright.
///
/// Recording spend and correcting what was recorded is `autonomous`, because an agent exists to
/// keep the ledger current. Moving money, changing a budget or a setting, deleting a category a
/// rule points at, and adding a webhook are `confirm`: they change what the app will spend or
/// where it will send data. Provisioning the model provider is `never`, because its API key
/// belongs in the OS keychain and never in a queue row (ADR-0010).
pub const TOOLS: &[Tool] = &[
    Tool {
        name: "accounts.list",
        description: "List the accounts.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "accounts.show",
        description: "Show one account.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "accounts.create",
        description: "Create an account.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "accounts.update",
        description: "Replace an account's name, type, currency or statement days.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "accounts.delete",
        description: "Soft-delete an account.",
        trust: Trust::Never,
        read_only: false,
    },
    Tool {
        name: "categories.list",
        description: "List the category tree.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "categories.show",
        description: "Show one category.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "categories.create",
        description: "Create a category, optionally under a parent.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "categories.update",
        description: "Rename a category or move it under another parent.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "categories.delete",
        description: "Soft-delete a category.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "merchants.list",
        description: "List the merchants.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "merchants.show",
        description: "Show one merchant.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "merchants.create",
        description: "Create a merchant.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "merchants.resolve",
        description: "Resolve raw text to a merchant.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "merchants.patterns.list",
        description: "List a merchant's learned patterns.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "merchants.patterns.create",
        description: "Teach a merchant a new pattern.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "merchants.patterns.update",
        description: "Replace one of a merchant's patterns.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "merchants.rule.show",
        description: "Show the category a merchant's transactions belong to.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "merchants.rule.save",
        description: "Set the category a merchant's transactions belong to.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "transactions.list",
        description: "List the live transactions.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "transactions.show",
        description: "Show one transaction.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "transactions.create",
        description: "Record a transaction. A client key, a natural-key match (account, amount, \
                      merchant, type and occurred_at day, against a row written within 24 hours) \
                      or a source transaction id replays the first write instead of recording a \
                      second.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "transactions.update",
        description: "Replace a transaction and its split lines.",
        trust: Trust::Autonomous,
        read_only: false,
    },
    Tool {
        name: "transfers.list",
        description: "List the transfers.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "transfers.show",
        description: "Show one transfer.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "transfers.create",
        description: "Record a transfer as two linked legs.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "transfers.fill",
        description: "Fill a pending transfer leg with its counterpart.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "budgets.view",
        description: "Show the budgets of one month and currency.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "budgets.set",
        description: "Set a category's monthly target.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "budgets.remove",
        description: "Remove a category's monthly target.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "config.show",
        description: "Show the runtime tunables.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "config.update",
        description: "Replace the runtime tunables.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "webhooks.list",
        description: "List the webhooks.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "webhooks.create",
        description: "Add a webhook address.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "webhooks.delete",
        description: "Remove a webhook.",
        trust: Trust::Confirm,
        read_only: false,
    },
    Tool {
        name: "insights.weekly",
        description: "Answer the weekly insight.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "onboarding.show",
        description: "Show where the guided first run stands.",
        trust: Trust::Autonomous,
        read_only: true,
    },
    Tool {
        name: "onboarding.provider",
        description: "Configure the model provider for the first run.",
        trust: Trust::Never,
        read_only: false,
    },
    Tool {
        name: "onboarding.backup",
        description: "Set the backup location for the first run.",
        trust: Trust::Confirm,
        read_only: false,
    },
];

/// The tools an agent sees: every classification but `never` (ADR-0011).
pub fn exposed() -> impl Iterator<Item = &'static Tool> {
    TOOLS.iter().filter(|tool| tool.trust != Trust::Never)
}

/// The tool an agent calls by name, whether or not a `never` tool hides it from the list.
pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_never_tool_is_absent_from_the_list() {
        let listed: Vec<_> = exposed().map(|tool| tool.name).collect();

        assert!(!listed.contains(&"accounts.delete"));
        assert_eq!(
            find("accounts.delete").expect("still classified").trust,
            Trust::Never
        );
        assert!(listed.contains(&"transactions.create"));
    }

    #[test]
    fn every_tool_name_is_unique_and_dotted() {
        let mut names: Vec<_> = TOOLS.iter().map(|tool| tool.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();

        assert_eq!(names.len(), count, "no tool is listed twice");
        assert!(TOOLS.iter().all(|tool| tool.name.contains('.')));
    }
}
