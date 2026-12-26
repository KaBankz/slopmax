//! What wants a look on the accounts: the overview lists it, and a
//! provider's mark in the sidebar takes its worst tone.

use slopmax_client::api::report::{Condition, Report};
use slopmax_client::api::{NoticeKind, Provider, Tone};
use slopmax_common::time::SignedDuration;

use crate::app::held_resets;
use crate::format::{self, Now};

/// Something about an account that wants a look.
#[derive(Debug, Clone, PartialEq)]
pub struct Attention {
    pub provider: Provider,
    /// The account it is about, by id.
    pub account: String,
    pub account_name: String,
    pub text: String,
    pub tone: Tone,
    pub remedy: Remedy,
}

/// What can be done about it from the overview, besides opening the
/// account (⏎).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    /// `R` redeems one of the account's limit resets.
    Redeem,
    /// Only a look: ⏎ opens the account.
    Show,
    /// Signing in again, which `slopmax login` does.
    SignIn,
}

/// What wants a look, most pressing first: an account signed out, one
/// limited that holds a limit reset, a window running out before it
/// resets, a limit reset soon to expire, then the report's nudges. An
/// account merely limited is slopmax's to work around.
pub fn attention(report: &Report, now: &Now) -> Vec<Attention> {
    let mut found = Vec::new();
    let three_days = SignedDuration::from_hours(72);
    for account in report.accounts.iter().filter(|a| !a.disabled) {
        let held = held_resets(account, now.at);
        let item = |text: String, tone: Tone, remedy| Attention {
            provider: account.provider,
            account: account.id.clone(),
            account_name: account.name.clone(),
            text,
            tone,
            remedy,
        };
        match account.condition.at(now.at) {
            Condition::SignInNeeded { .. } => {
                found.push(item("Sign in again".into(), Tone::Bad, Remedy::SignIn));
                continue;
            }
            Condition::Limited { .. } if held > 0 => found.push(item(
                format::count(held, "limit reset"),
                Tone::Warn,
                Remedy::Redeem,
            )),
            _ => {}
        }
        for window in account.windows.iter().filter(|w| w.model.is_none()) {
            if let Some((text, Tone::Warn)) = format::pace(window, now) {
                let title = format::span_title(window.span);
                found.push(item(format!("{title} · {text}"), Tone::Warn, Remedy::Show));
            }
        }
        let expiring = account
            .unexpired_resets(now.at)
            .filter_map(|r| r.expires_at)
            .filter(|at| at.duration_since(now.at) < three_days)
            .min();
        if let Some(at) = expiring {
            if let Some(alert) = found
                .iter_mut()
                .find(|alert| alert.account == account.id && alert.remedy == Remedy::Redeem)
            {
                alert.text.push_str(&format!(
                    " · {}expires in {}",
                    if held > 1 { "next " } else { "" },
                    now.until(at)
                ));
                continue;
            }
            found.push(item(
                format!(
                    "Limit reset expires in {} · {}",
                    now.until(at),
                    now.clock(at)
                ),
                Tone::Warn,
                Remedy::Redeem,
            ));
        }
    }
    for nudge in &report.nudges {
        let Some(account) = report.accounts.iter().find(|a| {
            nudge.account.as_deref() == Some(a.name.as_str())
                && nudge.provider.is_none_or(|p| p == a.provider)
        }) else {
            continue;
        };
        let already = found
            .iter()
            .any(|f| f.account == account.id && f.remedy == Remedy::Redeem);
        match nudge.kind {
            NoticeKind::ResetExpiring if !already => found.push(Attention {
                provider: account.provider,
                account: account.id.clone(),
                account_name: account.name.clone(),
                text: first_sentence(&now.retimed(&nudge.message, nudge.until)),
                tone: Tone::Warn,
                remedy: Remedy::Redeem,
            }),
            NoticeKind::QuotaUnused => {
                let at = nudge.until.unwrap_or(now.at);
                let Some(window) = account.long_window() else {
                    continue;
                };
                let period = format::span_title(window.span);
                let unused = format::quota_left(window.used_at(now.at));
                let worth = match nudge.worth {
                    Some(worth) if worth >= 0.5 => format!(" (~${worth:.0})"),
                    _ => String::new(),
                };
                found.push(Attention {
                    provider: account.provider,
                    account: account.id.clone(),
                    account_name: account.name.clone(),
                    text: format!(
                        "{period} · {unused} unused{worth} · resets in {}",
                        now.until(at)
                    ),
                    tone: Tone::Warn,
                    remedy: Remedy::Show,
                });
            }
            _ => {}
        }
    }
    found.sort_by_key(|f| f.tone != Tone::Bad);
    found
}

/// A notice's first sentence, without its full stop or the marks around a
/// command.
fn first_sentence(message: &str) -> String {
    let first = message.split(". ").next().unwrap_or(message);
    first.trim_end_matches('.').replace('`', "")
}
