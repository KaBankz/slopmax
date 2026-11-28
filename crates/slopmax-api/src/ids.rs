//! The names the API uses for providers, agents, strategies and the like.

use serde::{Deserialize, Serialize};

/// A provider slopmax pools accounts of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Grok,
    Anthropic,
    #[serde(rename = "openai")]
    OpenAi,
    Xai,
    Compat,
}

impl Provider {
    /// In the order requests try them.
    pub const ALL: [Self; 7] = [
        Self::Claude,
        Self::Codex,
        Self::Grok,
        Self::Anthropic,
        Self::OpenAi,
        Self::Xai,
        Self::Compat,
    ];

    /// As the wire and the CLI name it: `claude`, `openai`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Xai => "xai",
            Self::Compat => "compat",
        }
    }

    /// As people know it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "ChatGPT",
            Self::Grok => "Grok",
            Self::Anthropic => "Anthropic API",
            Self::OpenAi => "OpenAI API",
            Self::Xai => "xAI API",
            Self::Compat => "Compatible API",
        }
    }

    /// A subscription with usage windows, rather than a key billed per
    /// token.
    pub fn is_subscription(self) -> bool {
        matches!(self, Self::Claude | Self::Codex | Self::Grok)
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Display for Strategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A coding agent slopmax serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentId {
    ClaudeCode,
    Codex,
    GrokBuild,
}

/// How a new session picks its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    ResetFirst,
    FillFirst,
    LeastUsed,
    RoundRobin,
}

impl Strategy {
    pub const ALL: [Self; 4] = [
        Self::ResetFirst,
        Self::FillFirst,
        Self::LeastUsed,
        Self::RoundRobin,
    ];
}

/// A request and response format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    Messages,
    Responses,
    Chat,
}

/// The length of a usage window, shortest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Span {
    #[serde(rename = "5h")]
    FiveHours,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl Span {
    /// `5h`, `7d` or `30d`, as the wire has it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FiveHours => "5h",
            Self::Week => "7d",
            Self::Month => "30d",
        }
    }
}

/// What a notice is about. Each kind says what it is, whether it is sent
/// unless `[notify] events` says otherwise, and how front ends color it,
/// so a new kind is one more variant here and its arms below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoticeKind {
    /// Every account of a provider is limited or signed out, so its
    /// requests fail.
    Exhausted,
    /// A provider that was exhausted serves again.
    Recovered,
    /// An account's sign-in stopped working.
    SignedOut,
    /// A provider's pooled usage crossed one of `[notify] pool_usage`.
    PoolUsage,
    /// An account's usage crossed one of `[notify] account_usage`: it is
    /// about to run dry.
    RunningLow,
    /// Sessions were moved to another account, as the one they were on
    /// couldn't serve them.
    Switched,
    /// A limit reset expires within the day unredeemed.
    ResetExpiring,
    /// A week or month resets within the day with much of it unused.
    QuotaUnused,
    /// A newer slopmax is out.
    Update,
    /// One account hit a usage limit.
    Limited,
    /// A limited account serves again.
    Available,
    /// `slopmax notify test`'s check that notifications arrive.
    Test,
}

impl NoticeKind {
    /// Every kind but `test`, in the order they are listed.
    pub const ALL: [Self; 11] = [
        Self::Exhausted,
        Self::Recovered,
        Self::SignedOut,
        Self::PoolUsage,
        Self::RunningLow,
        Self::Switched,
        Self::ResetExpiring,
        Self::QuotaUnused,
        Self::Update,
        Self::Limited,
        Self::Available,
    ];

    /// As config.toml and the wire name it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exhausted => "exhausted",
            Self::Recovered => "recovered",
            Self::SignedOut => "signed-out",
            Self::PoolUsage => "pool-usage",
            Self::RunningLow => "running-low",
            Self::Switched => "switched",
            Self::ResetExpiring => "reset-expiring",
            Self::QuotaUnused => "quota-unused",
            Self::Update => "update",
            Self::Limited => "limited",
            Self::Available => "available",
            Self::Test => "test",
        }
    }

    /// When it is sent, in a phrase for people.
    pub fn about(self) -> &'static str {
        match self {
            Self::Exhausted => "every account of a provider is limited, so its requests fail",
            Self::Recovered => "a provider's requests are served again",
            Self::SignedOut => "an account needs signing in again",
            Self::PoolUsage => "a provider's pooled usage reaches a pool_usage threshold",
            Self::RunningLow => "an account's usage reaches an account_usage threshold",
            Self::Switched => "sessions move to another account, as theirs can't serve",
            Self::ResetExpiring => "a limit reset expires within the day unredeemed",
            Self::QuotaUnused => "a week resets within the day with much of it unused",
            Self::Update => "a newer slopmax is out",
            Self::Limited => "an account hits a usage limit",
            Self::Available => "a limited account serves again",
            Self::Test => "`slopmax notify test` checks the setup",
        }
    }

    /// Whether it is sent when `[notify] events` names none. Each
    /// account's limits coming and going are slopmax's to work around, and
    /// `running-low` and `switched` say what matters of them.
    pub fn by_default(self) -> bool {
        !matches!(self, Self::Limited | Self::Available)
    }

    /// How front ends color it.
    pub fn tone(self) -> Tone {
        match self {
            Self::Exhausted | Self::SignedOut => Tone::Bad,
            Self::Recovered | Self::Available | Self::Test => Tone::Good,
            Self::PoolUsage | Self::RunningLow | Self::ResetExpiring | Self::Limited => Tone::Warn,
            Self::Switched | Self::QuotaUnused | Self::Update => Tone::Accent,
        }
    }
}

/// How a front end colors a condition, a note or a window's use, so every
/// one colors them alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Good,
    Muted,
    Accent,
    Warn,
    Bad,
}

impl AgentId {
    /// As the API's paths name it: `claude-code`, `codex`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::GrokBuild => "grok-build",
        }
    }
}

impl std::fmt::Display for AgentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
