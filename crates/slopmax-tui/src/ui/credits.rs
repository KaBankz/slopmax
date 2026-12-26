//! Credit balances belong to individual wallets. A monthly spending cap
//! is a policy limit and can be much larger than the prepaid grant.
use ratatui::text::{Line, Span};
use slopmax_client::api::Tone;
use slopmax_client::api::report::{AccountView, Condition, Report, UsageCredits, tone_of_use};

use super::provider::{pool_indent, pool_meter};
use super::widgets::{Flow, remaining};
use crate::format::{self, Now};

fn amount(value: f64, currency: Option<&str>) -> String {
    match currency {
        Some("USD") if value > 0.0 && value < 0.005 => "<$0.01".into(),
        Some("USD") => format!("${value:.2}"),
        Some(code) => format!("{value} {code}"),
        None if value > 0. && value < 0.005 => "<0.01 credits".into(),
        None => {
            let hundredths = (value.abs() * 100.).round() as u64;
            let whole = format::grouped(hundredths / 100);
            let decimal = format!(".{:02}", hundredths % 100);
            let fraction = decimal.trim_end_matches('0').trim_end_matches('.');
            let sign = if value < 0. { "−" } else { "" };
            format!("{sign}{whole}{fraction} credits")
        }
    }
}

pub(super) fn reading(account: &AccountView) -> Option<&UsageCredits> {
    account.usage_credits.as_ref().filter(|c| {
        c.balance.is_some()
            || c.available
            || c.unlimited
            || c.enabled == Some(true)
            || c.limit.is_some()
            || [c.used, c.granted, c.non_promo_used]
                .into_iter()
                .flatten()
                .any(|n| n > 0.)
    })
}

fn balance(c: &UsageCredits) -> String {
    match c.balance {
        Some(n) => amount(n, c.currency.as_deref()),
        None if c.unlimited => "Unlimited".into(),
        None if c.available || c.enabled == Some(true) => "Unreported".into(),
        None => "—".into(),
    }
}

/// The wallet can still hold funds when spending is disabled.
pub(super) fn wallet(c: &UsageCredits) -> String {
    let value = balance(c);
    match (c.limit, c.enabled) {
        (Some(0.), _) => {
            let cap = format!("{} cap", amount(0., c.currency.as_deref()));
            if c.balance.is_none() {
                cap
            } else {
                format!("{cap} · {value}")
            }
        }
        (_, Some(false)) => format!("Off · {value}"),
        _ => value,
    }
}

/// Match the balance to its own active grants. Neither credit events nor a
/// spending cap tell us how much was originally in this wallet.
fn grant(c: &UsageCredits) -> Option<(f64, String)> {
    let left = c.balance?;
    let total = c.granted?;
    if c.unlimited || !total.is_finite() || total <= 0. || !(0.0..=total).contains(&left) {
        return None;
    }
    let unit = c.currency.as_deref();
    let full = amount(total, unit);
    let full = full.strip_suffix(".00").unwrap_or(&full);
    let detail = format!("{} / {full}", amount(left, unit));
    Some(((total - left) / total * 100., detail))
}

/// A grant gets a meter. A balance without a total gets its native unit.
/// Never add wallets across logins, since a team can share its funds.
pub(super) fn pool(flow: &mut Flow<'_>, accounts: &[&AccountView]) -> bool {
    let readings: Vec<_> = accounts
        .iter()
        .filter_map(|a| Some((a.name.as_str(), reading(a)?)))
        .collect();
    if readings.is_empty() {
        return false;
    }
    let grants: Vec<_> = readings
        .iter()
        .filter_map(|(name, c)| Some((*name, grant(c)?)))
        .collect();
    if !grants.is_empty() {
        let multiple = grants.len() > 1;
        if multiple {
            flow.wrapped("Usage credits", flow.theme.muted(), 2);
        }
        for (name, (used, detail)) in grants {
            let label = if multiple {
                format::fit_name(name, pool_indent(flow.width) as usize - 3)
            } else {
                "Usage credits".to_owned()
            };
            pool_meter(flow, &label, used, Some(detail));
        }
        return true;
    }
    let theme = flow.theme;
    // Multiple wallets are itemized in the provider's account rows.
    let value = match readings.as_slice() {
        [(_, c)] => wallet(c),
        _ => format::count(readings.len() as u64, "account"),
    };
    let indent = pool_indent(flow.width).max(17);
    flow.columns(&[indent, flow.width.saturating_sub(indent)], 0, |i, col| {
        if i == 0 {
            col.line(Line::from(Span::styled("  Usage credits", theme.muted())));
        } else {
            col.wrapped(&value, theme.strong(), 0);
        }
    });
    true
}

/// An estimate describes what the current wallet could buy. The two
/// intervals assume different workloads and must never be added together.
fn estimates(flow: &mut Flow<'_>, c: &UsageCredits, indent: u16) {
    if !c.available || c.unlimited || c.balance.is_none_or(|b| b <= 0.) {
        return;
    }
    let mut ranges = Vec::new();
    for (range, kind) in [
        (c.approx_local_messages, "local"),
        (c.approx_cloud_messages, "cloud"),
    ] {
        if let Some([low, high]) = range {
            ranges.push(format!(
                "{}–{} {kind}",
                format::grouped(low),
                format::grouped(high)
            ));
        }
    }
    if !ranges.is_empty() {
        flow.wrapped(
            &format!("≈ {} messages", ranges.join(" or ")),
            flow.theme.muted(),
            indent,
        );
    }
}

/// In a one-account quota summary the wallet appears once, next to the
/// included windows, together with the route's paid-usage state.
pub(super) fn tile(
    flow: &mut Flow<'_>,
    account: &AccountView,
    c: &UsageCredits,
    report: &Report,
    now: &Now,
) {
    let theme = flow.theme;
    flow.line(Line::from(Span::styled("Usage credits", theme.strong())));
    if let Some((used, detail)) = grant(c) {
        let style = theme.strong().patch(theme.tone(tone_of_use(used)));
        flow.wrapped(
            &format!("{} left   {detail}", format::quota_left(used)),
            style,
            0,
        );
        flow.line(Line::from(remaining(theme, used, flow.width, false)));
    } else {
        flow.wrapped(&wallet(c), theme.strong(), 0);
    }
    if let Some(status) = account.credit_summary(now.at, report.next_for(account.provider)) {
        let (label, tone) = if status.paid {
            ("Using paid credits", Tone::Warn)
        } else if !c.available || matches!(account.condition.at(now.at), Condition::Limited { .. })
        {
            ("Unavailable", Tone::Muted)
        } else {
            ("Available", Tone::Muted)
        };
        flow.wrapped(label, theme.tone(tone), 0);
    }
    spending(flow, c, 0);
    estimates(flow, c, 0);
}

/// Multiple accounts share the quota summary. Attach each spending
/// counter to the login it belongs to, without repeating the pool meter.
pub(super) fn account(flow: &mut Flow<'_>, account: &AccountView, report: &Report, now: &Now) {
    let theme = flow.theme;
    let summary = account.credit_summary(now.at, report.next_for(account.provider));
    let Some(c) = reading(account) else {
        if let Some(summary) = summary {
            flow.wrapped(summary.status, theme.muted(), 2);
        }
        return;
    };
    let label = summary.as_ref().map_or("Usage credits", |s| s.status);
    let style = if summary.is_some_and(|s| s.paid) {
        theme.strong().patch(theme.tone(Tone::Warn))
    } else {
        theme.muted()
    };
    flow.wrapped(&format!("{label} · {}", wallet(c)), style, 2);
    spending(flow, c, 2);
    estimates(flow, c, 2);
}

/// These account-wide counters use the provider's billing periods. They
/// can overlap, so keep them labeled separately beside this wallet.
fn spending(flow: &mut Flow<'_>, c: &UsageCredits, indent: u16) {
    let money = |v| amount(v, c.currency.as_deref());
    let mut details = Vec::new();
    match (c.used, c.limit) {
        (Some(used), Some(limit)) if limit > 0. => {
            details.push(format!("This month  {} / {}", money(used), money(limit)));
        }
        (Some(used), _) if used > 0. || c.limit != Some(0.) => {
            details.push(format!("This month  {}", money(used)));
        }
        (None, Some(limit)) if limit > 0. => {
            details.push(format!("Monthly cap  {}", money(limit)));
        }
        _ => {}
    }
    if let Some(used) = c.non_promo_used {
        details.push(format!("Prepaid used  {}", money(used)));
    }
    if !details.is_empty() {
        flow.wrapped(&details.join("   ·   "), flow.theme.muted(), indent);
    }
}
