//! Claude's usage windows: response headers, the usage endpoint, and 429s.

use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

use crate::limits::{
    Limits, PoolWindow, Refusal, UsageCredits, Window, header, header_f64, header_time, parse_time,
    retry_after,
};
use crate::time::{SignedDuration, Timestamp};

const UNIFIED: &str = "anthropic-ratelimit-unified-";

/// One of Claude's two unified windows, with its header names written out,
/// so reading and writing them on every response formats nothing.
struct Unified {
    key: &'static str,
    claim: &'static str,
    utilization: HeaderName,
    reset: HeaderName,
    status: HeaderName,
    surpassed: HeaderName,
}

static WINDOWS: [Unified; 2] = [
    Unified {
        key: "5h",
        claim: "five_hour",
        utilization: HeaderName::from_static("anthropic-ratelimit-unified-5h-utilization"),
        reset: HeaderName::from_static("anthropic-ratelimit-unified-5h-reset"),
        status: HeaderName::from_static("anthropic-ratelimit-unified-5h-status"),
        surpassed: HeaderName::from_static("anthropic-ratelimit-unified-5h-surpassed-threshold"),
    },
    Unified {
        key: "7d",
        claim: "seven_day",
        utilization: HeaderName::from_static("anthropic-ratelimit-unified-7d-utilization"),
        reset: HeaderName::from_static("anthropic-ratelimit-unified-7d-reset"),
        status: HeaderName::from_static("anthropic-ratelimit-unified-7d-status"),
        surpassed: HeaderName::from_static("anthropic-ratelimit-unified-7d-surpassed-threshold"),
    },
];

const STATUS: HeaderName = HeaderName::from_static("anthropic-ratelimit-unified-status");
const CLAIM: HeaderName =
    HeaderName::from_static("anthropic-ratelimit-unified-representative-claim");
const RESET: HeaderName = HeaderName::from_static("anthropic-ratelimit-unified-reset");
const OVERAGE: HeaderName = HeaderName::from_static("anthropic-ratelimit-unified-overage-status");

/// Claude: `anthropic-ratelimit-unified-{5h,7d}-{utilization,reset}`.
/// Utilization is a 0–1 fraction; resets are unix seconds.
pub fn from_headers(headers: &HeaderMap, now: Timestamp) -> Option<Limits> {
    let windows: Vec<Window> = WINDOWS
        .iter()
        .filter_map(|w| {
            let fraction = match header(headers, &w.status) {
                Some("rejected") => 1.0,
                _ => header_f64(headers, &w.utilization)?,
            };
            Some(Window::new(
                w.key,
                fraction * 100.0,
                header_time(headers, &w.reset),
            ))
        })
        .collect();
    // Claude can return a successful response with a rejected plan
    // window when the overage claim covers the request.
    let disabled = header(
        headers,
        "anthropic-ratelimit-unified-overage-disabled-reason",
    )
    .is_some_and(|s| !s.is_empty());
    let available = match header(headers, &OVERAGE) {
        _ if disabled => Some(false),
        Some("allowed" | "allowed_warning") => Some(true),
        Some("rejected") => Some(false),
        _ => None,
    };
    let credits = available.map(|available| UsageCredits {
        available,
        ..Default::default()
    });
    Limits::observed(windows, credits, now)
}

pub fn credit_headers(credits: &UsageCredits, out: &mut Vec<(HeaderName, HeaderValue)>) {
    let status = if credits.available {
        "allowed"
    } else {
        "rejected"
    };
    out.push((OVERAGE, HeaderValue::from_static(status)));
}

/// Removes the upstream's `anthropic-ratelimit-unified-*` headers, for the
/// pool's standing to take their place.
pub fn strip_standing(headers: &mut HeaderMap) {
    // Each name is copied out before it is removed, as the map cannot
    // change while it is searched; onto the stack, as the names are short.
    let mut copy = [0u8; 96];
    while let Some(name) = headers.keys().find(|n| n.as_str().starts_with(UNIFIED)) {
        let name = name.as_str();
        match copy.get_mut(..name.len()) {
            Some(copy) => {
                copy.copy_from_slice(name.as_bytes());
                headers.remove(std::str::from_utf8(copy).expect("header names are ASCII"));
            }
            None => {
                let name = name.to_owned();
                headers.remove(name);
            }
        }
    }
}

/// The pool's standing, to put in place of the serving account's so the
/// agent sees one account. This follows Claude Code's contract for
/// gateways: strip the upstream's `anthropic-ratelimit-unified-*` headers
/// ([`strip_standing`]) and report the caller's own standing, warning past
/// 75% and again past 95%.
pub fn pool_headers(windows: &[PoolWindow], out: &mut Vec<(HeaderName, HeaderValue)>) {
    let status = |warning: bool| {
        HeaderValue::from_static(if warning {
            "allowed_warning"
        } else {
            "allowed"
        })
    };
    let mut fullest: Option<(&PoolWindow, &'static str)> = None;
    for window in windows {
        let Some(names) = WINDOWS.iter().find(|w| w.key == window.span) else {
            continue;
        };
        // Below 1 while requests are still served.
        let fraction = (window.used / 100.0).clamp(0.0, 0.99);
        let passed = [(0.95, "0.95"), (0.75, "0.75")]
            .into_iter()
            .find(|(t, _)| fraction >= *t);
        if let Ok(value) = HeaderValue::try_from(format!("{fraction:.2}")) {
            out.push((names.utilization.clone(), value));
        }
        out.push((names.status.clone(), status(passed.is_some())));
        if let Some(at) = window.resets_at {
            out.push((names.reset.clone(), HeaderValue::from(at.as_second())));
        }
        if let Some((_, threshold)) = passed {
            out.push((names.surpassed.clone(), HeaderValue::from_static(threshold)));
        }
        if fullest.is_none_or(|(f, _)| window.used > f.used) {
            fullest = Some((window, names.claim));
        }
    }
    let Some((window, claim)) = fullest else {
        return;
    };
    let warning = window.used >= 75.0;
    out.push((STATUS, status(warning)));
    if warning {
        out.push((CLAIM, HeaderValue::from_static(claim)));
    }
    if let Some(at) = window.resets_at {
        out.push((RESET, HeaderValue::from(at.as_second())));
    }
}

/// Claude reports a monthly spend cap and sometimes a separate prepaid
/// balance. The cap alone says nothing about how much was purchased.
fn usage_credits(body: &Value) -> Option<UsageCredits> {
    let extra = &body["extra_usage"];
    let spend = &body["spend"];
    let active = spend["enabled"].as_bool();
    let enabled = extra["is_enabled"].as_bool().or(active)?
        && active != Some(false)
        && extra["user_disabled"] != true;
    let mut available =
        enabled && extra["spend_limit_reached"] != true && extra["credits_can_pay"] != "no";
    for section in [extra, spend, &extra["daily"], &extra["weekly"]] {
        if section["disabled_reason"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            available = false;
        }
    }
    let full = |section: &Value| {
        ["utilization", "percent"]
            .iter()
            .any(|key| section[key].as_f64().is_some_and(|p| p >= 100.0))
    };
    available &= !full(&extra["daily"]) && !full(&extra["weekly"]);
    // Older responses give cents in extra_usage. The newer spend fields
    // each give their own currency exponent, including zero for e.g. JPY.
    let mut amount = |name: &str, legacy: &str| {
        let money = money_object(&spend[name]);
        let (minor, exponent) = if !money.is_null() {
            (&money["amount_minor"], &money["exponent"])
        } else if extra[legacy].is_null() {
            return None;
        } else {
            (&extra[legacy], &extra["decimal_places"])
        };
        let Some((minor, scale)) = minor.as_f64().zip(scale(exponent)) else {
            available = false;
            return None;
        };
        Some(minor / scale)
    };
    let limit = amount("limit", "monthly_limit");
    let used = amount("used", "used_credits");
    let balance = amount("balance", "balance");
    // spend.percent is rounded to whole percentages. Do not cut off
    // paid usage early when the actual amounts still show room.
    if used.is_none() || limit.is_none() {
        available &= !full(extra) && !full(spend);
    }
    let currency = [
        extra,
        money_object(&spend["used"]),
        money_object(&spend["limit"]),
        money_object(&spend["balance"]),
    ]
    .iter()
    .find_map(|m| m["currency"].as_str())
    .unwrap_or("USD");
    Some(UsageCredits {
        enabled: Some(enabled),
        available: available
            && limit.is_none_or(|cap| cap > used.unwrap_or(0.0).max(0.0))
            && balance.is_none_or(|b| b > 0.0),
        currency: (currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_alphabetic()))
            .then(|| currency.to_ascii_uppercase()),
        used,
        limit,
        balance,
        ..Default::default()
    })
}

/// An amount can be a money object or a choice between money and credits.
pub(super) fn money_object(value: &Value) -> &Value {
    if value["money"].is_object() {
        &value["money"]
    } else if value["credits"].is_object() {
        &value["credits"]
    } else if value.get("money") == Some(&Value::Null) && value.get("credits") == Some(&Value::Null)
    {
        &Value::Null
    } else {
        value
    }
}

pub(super) fn scale(exponent: &Value) -> Option<f64> {
    let digits = if exponent.is_null() {
        2
    } else {
        exponent.as_u64()?
    };
    (digits <= 9).then(|| 10f64.powi(digits as i32))
}

/// Claude `GET /api/oauth/usage`: `five_hour`, `seven_day`, and model-scoped
/// weekly limits, with utilization in percent and ISO reset times.
pub fn from_usage(body: &Value, now: Timestamp) -> Limits {
    let window = |key: &str, span: &str| {
        let w = body.get(key)?;
        let used = w.get("utilization")?.as_f64()?;
        Some(Window::new(
            span,
            used,
            w.get("resets_at").and_then(parse_time),
        ))
    };
    let mut windows: Vec<Window> = [window("five_hour", "5h"), window("seven_day", "7d")]
        .into_iter()
        .flatten()
        .collect();

    let rows = body
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for limit in rows {
        let Some(used) = limit.get("percent").and_then(Value::as_f64) else {
            continue;
        };
        let reset = limit.get("resets_at").and_then(parse_time);
        let kind = limit.get("kind").and_then(Value::as_str);
        if let Some("session" | "weekly_all") = kind {
            let span = if kind == Some("session") { "5h" } else { "7d" };
            if !windows.iter().any(|w| w.model.is_none() && w.span == span) {
                windows.push(Window::new(span, used, reset));
            }
            continue;
        }
        if kind != Some("weekly_scoped") {
            continue;
        }
        let model = limit
            .pointer("/scope/model/display_name")
            .and_then(Value::as_str);
        if let Some(model) = model {
            windows.push(Window {
                model: Some(model.into()),
                ..Window::new("7d", used, reset)
            });
        }
    }
    // Older payloads carry per-model weekly windows as top-level keys.
    for (key, model) in [("seven_day_opus", "Opus"), ("seven_day_sonnet", "Sonnet")] {
        if !windows.iter().any(|w| w.model.as_deref() == Some(model))
            && let Some(w) = window(key, "7d")
        {
            windows.push(Window {
                model: Some(model.into()),
                ..w
            });
        }
    }
    Limits {
        windows,
        observed_at: Some(now),
        reset_credits: None,
        usage_credits: usage_credits(body),
    }
}

/// Whether a 429 refuses fast mode for want of usage credits rather than
/// for a spent window. That belongs to the request: every account would
/// answer the same, and all of them stay healthy for ordinary requests.
pub fn fast_mode_refused(headers: &HeaderMap, body: &[u8]) -> bool {
    let window_rejected = ["5h-", "7d-"].iter().any(|key| {
        header(headers, format!("anthropic-ratelimit-unified-{key}status")) == Some("rejected")
    });
    if window_rejected {
        return false;
    }
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_lowercase))
        .unwrap_or_else(|| String::from_utf8_lossy(body).to_lowercase());
    message.contains("fast request rejected")
        || (message.contains("fast")
            && (message.contains("usage credits") || message.contains("credits are required")))
}

/// Claude's longest window, a week, and an hour for clock skew. A reset
/// further off is a billing boundary, not a window coming back.
const LONGEST_WINDOW: SignedDuration = SignedDuration::from_hours(7 * 24 + 1);

/// Classifies a Claude 429 from its unified rate-limit headers.
///
/// A rejected 5h or 7d window blocks the whole account until the latest of
/// the rejected resets. A rejection that only involves the overage-included
/// window (`7d_oi`) or extra usage caps one model, not the account.
///
/// A reset that is not a window's is ignored: when extra usage is the
/// representative claim, the unified reset can be the monthly billing
/// boundary (the same time as the overage reset), which would set the
/// account or model aside for weeks.
pub fn refusal(headers: &HeaderMap, model: Option<&str>, now: Timestamp) -> Refusal {
    let status = |key: &str| header(headers, format!("anthropic-ratelimit-unified-{key}status"));
    let rejected = |key: &str| status(key) == Some("rejected");
    let reset = |key: &str| header_time(headers, format!("anthropic-ratelimit-unified-{key}reset"));
    let overage_claim = header(headers, "anthropic-ratelimit-unified-representative-claim")
        .is_some_and(|claim| claim.contains("overage"));
    let unified_reset = reset("").filter(|at| !(overage_claim && Some(*at) == reset("overage-")));
    let latest = |candidates: &mut dyn Iterator<Item = Timestamp>| {
        candidates
            .filter(|at| *at > now && *at <= now + LONGEST_WINDOW)
            .max()
    };

    let shared: Vec<&str> = ["5h-", "7d-"].into_iter().filter(|k| rejected(k)).collect();
    if !shared.is_empty() {
        let until = latest(
            &mut shared
                .iter()
                .filter_map(|k| reset(k))
                .chain(retry_after(headers, now))
                .chain(unified_reset),
        );
        return Refusal::Exhausted { until, model: None };
    }
    if rejected("") {
        let overage_only =
            rejected("7d_oi-") || status("overage-") == Some("rejected") || overage_claim;
        let until = latest(
            &mut [reset("7d_oi-"), unified_reset, retry_after(headers, now)]
                .into_iter()
                .flatten(),
        );
        let model = overage_only.then(|| model.map(str::to_owned)).flatten();
        return Refusal::Exhausted { until, model };
    }
    Refusal::Throttled {
        until: retry_after(headers, now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;

    /// The pool's standing in place of the account's, as the proxy puts it.
    fn show(windows: &[PoolWindow], headers: &mut HeaderMap) {
        super::super::Claude.show_pool(windows, headers);
    }

    #[test]
    fn pool_headers_replace_the_accounts() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("anthropic-ratelimit-unified-status", "allowed_warning"),
            ("anthropic-ratelimit-unified-5h-utilization", "0.97"),
            ("anthropic-ratelimit-unified-overage-status", "allowed"),
            (
                "anthropic-ratelimit-unified-representative-claim",
                "five_hour",
            ),
            ("request-id", "req_1"),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        let reset = Timestamp::from_second(5_000).unwrap();
        let pool = [
            PoolWindow {
                span: "5h",
                used: 48.5,
                resets_at: Some(reset),
            },
            PoolWindow {
                span: "7d",
                used: 30.0,
                resets_at: None,
            },
        ];
        show(&pool, &mut headers);
        let get = |name: &str| headers.get(name).map(|v| v.to_str().unwrap());
        assert_eq!(get("anthropic-ratelimit-unified-status"), Some("allowed"));
        assert_eq!(
            get("anthropic-ratelimit-unified-5h-utilization"),
            Some("0.48")
        );
        assert_eq!(get("anthropic-ratelimit-unified-5h-reset"), Some("5000"));
        assert_eq!(
            get("anthropic-ratelimit-unified-7d-utilization"),
            Some("0.30")
        );
        assert_eq!(get("anthropic-ratelimit-unified-reset"), Some("5000"));
        assert_eq!(
            get("anthropic-ratelimit-unified-representative-claim"),
            None
        );
        assert_eq!(get("anthropic-ratelimit-unified-overage-status"), None);
        assert_eq!(get("request-id"), Some("req_1"));

        // A pool running low warns as one account would.
        let low = [PoolWindow {
            span: "7d",
            used: 96.0,
            resets_at: Some(reset),
        }];
        show(&low, &mut headers);
        let get = |name: &str| headers.get(name).map(|v| v.to_str().unwrap());
        assert_eq!(
            get("anthropic-ratelimit-unified-status"),
            Some("allowed_warning")
        );
        assert_eq!(
            get("anthropic-ratelimit-unified-representative-claim"),
            Some("seven_day")
        );
        assert_eq!(
            get("anthropic-ratelimit-unified-7d-surpassed-threshold"),
            Some("0.95")
        );
        assert_eq!(get("anthropic-ratelimit-unified-5h-utilization"), None);
    }
    use http::HeaderValue;
    use serde_json::json;

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).unwrap()
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        map
    }

    #[test]
    fn claude_headers_convert_fractions_to_percent() {
        let h = headers(&[
            ("anthropic-ratelimit-unified-5h-utilization", "0.53"),
            ("anthropic-ratelimit-unified-5h-reset", "2000"),
            ("anthropic-ratelimit-unified-7d-utilization", "0.1"),
        ]);
        let limits = from_headers(&h, ts(1000)).unwrap();
        assert_eq!(limits.windows[0].span, "5h");
        assert!((limits.windows[0].used - 53.0).abs() < 1e-9);
        assert_eq!(limits.windows[0].resets_at, Some(ts(2000)));
        assert_eq!(limits.windows[1].resets_at, None);
        assert!(from_headers(&HeaderMap::new(), ts(0)).is_none());
    }

    #[test]
    fn extra_usage_covers_full_windows_without_turning_a_cap_into_a_balance() {
        let body = json!({
            "seven_day": { "utilization": 100, "resets_at": 9000 },
            "extra_usage": { "is_enabled": true, "monthly_limit": 25000,
                "used_credits": 1250, "currency": "usd", "utilization": 5.0 },
            "spend": { "enabled": true, "balance": null }
        });
        let limits = from_usage(&body, ts(1000));
        assert!(limits.included_exhausted(ts(1000)));
        assert!(!limits.is_exhausted(ts(1000)));
        assert_eq!(limits.score(ts(1000)), 100.0);
        let credits = limits.usage_credits.unwrap();
        assert_eq!(credits.currency.as_deref(), Some("USD"));
        assert_eq!((credits.used, credits.limit), (Some(12.5), Some(250.0)));
        assert_eq!(credits.balance, None);
        assert!(!credits.unlimited);

        let no_cap = json!({"extra_usage": {"is_enabled": true, "monthly_limit": null}});
        assert!(from_usage(&no_cap, ts(0)).has_usage_credits());
        let spend = json!({
            "limits": [{"kind":"weekly_all","percent":100,"resets_at":8000}],
            "spend": { "enabled": true,
                "balance": {"amount_minor": 25000, "currency":"USD", "exponent":2} }
        });
        let paid = from_usage(&spend, ts(0));
        assert!(paid.needs_credits(None, ts(1000)));
        assert_eq!(paid.usage_credits.unwrap().balance, Some(250.0));
    }

    #[test]
    fn rounded_spend_percent_does_not_override_exact_monthly_amounts() {
        let body = json!({"spend":{
            "enabled":true, "percent":100,
            "used":{"amount_minor":9998, "currency":"USD","exponent":2},
            "limit":{"amount_minor":10000,"currency":"USD","exponent":2},
            "balance":{"money":null,"credits":null}
        }});
        assert!(from_usage(&body, ts(0)).has_usage_credits());
    }

    #[test]
    fn usage_credits_require_enablement_and_room_under_every_reported_cap() {
        for extra in [
            Value::Null,
            json!({"monthly_limit": 25000, "used_credits": 0}),
            json!({"is_enabled": false, "monthly_limit": 25000}),
            json!({"is_enabled": true, "user_disabled": true}),
            json!({"is_enabled": true, "spend_limit_reached": true}),
            json!({"is_enabled": true, "credits_can_pay": "no"}),
            json!({"is_enabled": true, "disabled_reason": "out_of_credits"}),
            json!({"is_enabled": true, "monthly_limit": 0}),
            json!({"is_enabled": true, "balance": "invalid"}),
            json!({"is_enabled": true, "decimal_places": -1, "balance": 100}),
            json!({"is_enabled": true, "monthly_limit": 25000, "used_credits": 25000}),
            json!({"is_enabled": true, "utilization": 100}),
            json!({"is_enabled": true, "daily": {"utilization": 102.5}}),
        ] {
            let body = json!({"five_hour":{"utilization":100}, "extra_usage":extra});
            assert!(from_usage(&body, ts(1000)).is_exhausted(ts(1000)), "{body}");
        }
        let depleted = json!({"extra_usage":{"is_enabled":true},
            "spend":{"balance":{"amount_minor":0,"currency":"USD","exponent":2}}});
        assert!(!from_usage(&depleted, ts(0)).has_usage_credits());
    }

    #[test]
    fn overage_headers_distinguish_covered_and_refused_windows() {
        let mut h = headers(&[
            ("anthropic-ratelimit-unified-7d-status", "rejected"),
            ("anthropic-ratelimit-unified-7d-reset", "9000"),
            (
                "anthropic-ratelimit-unified-overage-status",
                "allowed_warning",
            ),
        ]);
        assert!(
            from_headers(&h, ts(1000))
                .unwrap()
                .needs_credits(None, ts(1000))
        );
        h.insert(
            "anthropic-ratelimit-unified-overage-disabled-reason",
            HeaderValue::from_static("out_of_credits"),
        );
        assert!(from_headers(&h, ts(1000)).unwrap().is_exhausted(ts(1000)));
        let rejection = headers(&[("anthropic-ratelimit-unified-overage-status", "rejected")]);
        assert!(
            !from_headers(&rejection, ts(1000))
                .unwrap()
                .has_usage_credits()
        );
    }

    #[test]
    fn claude_usage_reads_shared_and_scoped_windows() {
        let body = json!({
            "five_hour": { "utilization": 33.0, "resets_at": "2026-10-04T07:20:00.250378+00:00" },
            "seven_day": { "utilization": 47.0, "resets_at": "2026-10-05T04:00:00+00:00" },
            "seven_day_opus": null,
            "limits": [
                { "kind": "session", "percent": 33 },
                { "kind": "weekly_scoped", "percent": 58, "resets_at": "2026-10-05T04:00:00+00:00",
                  "scope": { "model": { "display_name": "Fable" } } }
            ]
        });
        let limits = from_usage(&body, ts(0));
        let labels: Vec<String> = limits.windows.iter().map(Window::label).collect();
        assert_eq!(labels, ["5h", "7d", "7d Fable"]);
        assert_eq!(
            limits.score(ts(0)),
            47.0,
            "scoped windows do not drive the score"
        );
    }

    #[test]
    fn claude_refusal_blocks_until_latest_rejected_reset() {
        let h = headers(&[
            ("anthropic-ratelimit-unified-status", "rejected"),
            ("anthropic-ratelimit-unified-5h-status", "rejected"),
            ("anthropic-ratelimit-unified-5h-reset", "3000"),
            ("anthropic-ratelimit-unified-7d-status", "allowed"),
            ("anthropic-ratelimit-unified-7d-reset", "9000"),
            ("retry-after", "60"),
        ]);
        let refusal = refusal(&h, Some("claude-x"), ts(1000));
        assert_eq!(
            refusal,
            Refusal::Exhausted {
                until: Some(ts(3000)),
                model: None
            }
        );
    }

    #[test]
    fn claude_overage_only_refusal_scopes_to_model() {
        let h = headers(&[
            ("anthropic-ratelimit-unified-status", "rejected"),
            ("anthropic-ratelimit-unified-5h-status", "allowed"),
            ("anthropic-ratelimit-unified-7d-status", "allowed"),
            ("anthropic-ratelimit-unified-7d_oi-status", "rejected"),
            ("anthropic-ratelimit-unified-7d_oi-reset", "7000"),
        ]);
        let refusal = refusal(&h, Some("claude-fable-5"), ts(1000));
        assert_eq!(
            refusal,
            Refusal::Exhausted {
                until: Some(ts(7000)),
                model: Some("claude-fable-5".into())
            }
        );
    }

    #[test]
    fn fast_mode_credit_refusals_are_told_apart() {
        let body = br#"{"type":"error","error":{"type":"rate_limit_error","message":"Usage credits are required for fast mode."}}"#;
        assert!(fast_mode_refused(&HeaderMap::new(), body));
        let spent = headers(&[("anthropic-ratelimit-unified-5h-status", "rejected")]);
        assert!(
            !fast_mode_refused(&spent, body),
            "a spent window comes first"
        );
        let limit = br#"{"type":"error","error":{"type":"rate_limit_error","message":"limit"}}"#;
        assert!(!fast_mode_refused(&HeaderMap::new(), limit));
    }

    #[test]
    fn claude_plain_429_is_throttling() {
        let h = headers(&[("retry-after", "5")]);
        assert_eq!(
            refusal(&h, None, ts(1000)),
            Refusal::Throttled {
                until: Some(ts(1005))
            }
        );
    }

    #[test]
    fn claude_billing_boundaries_are_not_resets() {
        let month = 1000 + 20 * 86_400;
        let h = headers(&[
            ("anthropic-ratelimit-unified-status", "rejected"),
            (
                "anthropic-ratelimit-unified-representative-claim",
                "overage",
            ),
            ("anthropic-ratelimit-unified-reset", &month.to_string()),
            (
                "anthropic-ratelimit-unified-overage-reset",
                &month.to_string(),
            ),
            ("anthropic-ratelimit-unified-overage-status", "rejected"),
            ("retry-after", "120"),
        ]);
        assert_eq!(
            refusal(&h, Some("claude-fable-5"), ts(1000)),
            Refusal::Exhausted {
                until: Some(ts(1120)),
                model: Some("claude-fable-5".into())
            },
            "the billing boundary is not when the model comes back"
        );
    }

    #[test]
    fn claude_resets_past_a_week_are_ignored() {
        let h = headers(&[
            ("anthropic-ratelimit-unified-status", "rejected"),
            ("anthropic-ratelimit-unified-5h-status", "rejected"),
            ("anthropic-ratelimit-unified-5h-reset", "3000"),
            (
                "anthropic-ratelimit-unified-reset",
                &(1000 + 30 * 86_400).to_string(),
            ),
        ]);
        assert_eq!(
            refusal(&h, None, ts(1000)),
            Refusal::Exhausted {
                until: Some(ts(3000)),
                model: None
            }
        );
        let week = 1000 + 7 * 86_400;
        let h = headers(&[
            ("anthropic-ratelimit-unified-status", "rejected"),
            ("anthropic-ratelimit-unified-7d-status", "rejected"),
            ("anthropic-ratelimit-unified-7d-reset", &week.to_string()),
        ]);
        assert_eq!(
            refusal(&h, None, ts(1000)),
            Refusal::Exhausted {
                until: Some(ts(week)),
                model: None
            },
            "a full week is still a window"
        );
    }
}
