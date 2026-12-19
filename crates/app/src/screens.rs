//! The top-level screens the shell navigates to. Each one is a stub until its ticket
//! lands; the shell only owns the navigation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Accounts,
    Transactions,
    Categories,
    Budgets,
    Scheduled,
    Insights,
    Alerts,
    Approvals,
    Settings,
}

impl Screen {
    /// Every screen, in navigation order.
    pub const ALL: [Self; 9] = [
        Self::Accounts,
        Self::Transactions,
        Self::Categories,
        Self::Budgets,
        Self::Scheduled,
        Self::Insights,
        Self::Alerts,
        Self::Approvals,
        Self::Settings,
    ];

    /// The label in the navigation.
    pub fn title(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Transactions => "Transactions",
            Self::Categories => "Categories",
            Self::Budgets => "Budgets",
            Self::Scheduled => "Scheduled",
            Self::Insights => "Insights",
            Self::Alerts => "Alerts",
            Self::Approvals => "Approvals",
            Self::Settings => "Settings",
        }
    }

    /// The element id the navigation item carries.
    pub fn key(self) -> &'static str {
        match self {
            Self::Accounts => "accounts",
            Self::Transactions => "transactions",
            Self::Categories => "categories",
            Self::Budgets => "budgets",
            Self::Scheduled => "scheduled",
            Self::Insights => "insights",
            Self::Alerts => "alerts",
            Self::Approvals => "approvals",
            Self::Settings => "settings",
        }
    }

    /// What the screen will hold once it is built.
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts, each holding one currency, land here.",
            Self::Transactions => {
                "Typed transactions, their splits and the review queue land here."
            }
            Self::Categories => "The hierarchical category tree lands here.",
            Self::Budgets => "Per-category budgets, rollover and committed spend land here.",
            Self::Scheduled => "Recurring scheduled transactions and their projection land here.",
            Self::Insights => "Plain-language questions and the weekly insight land here.",
            Self::Alerts => "Budget alerts and their read state land here.",
            Self::Approvals => "Agent operations waiting for their approval land here.",
            Self::Settings => "First-run setup, the model provider and backups land here.",
        }
    }
}

impl Default for Screen {
    fn default() -> Self {
        Self::ALL[0]
    }
}
