//! ChatGPT's usage windows: response headers, the usage endpoint, and
//! refusals.

use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::limits::{
    Limits, PoolWindow, Refusal, UsageCredits, Window, header, header_f64, header_time, parse_time,
    retry_after, span_for,
};
use crate::time::{SignedDuration, Timestamp};

/// One of Codex's two window slots, with its header names written out, so
/// reading and writing them on every response formats nothing.
struct Slot {
    used_percent: HeaderName,
    window_minutes: HeaderName,
    reset_at: HeaderName,
    reset_after_seconds: HeaderName,
    over_secondary_limit_percent: HeaderName,
}

/// `x-codex-primary-*` and `x-codex-secondary-*`.
static SLOTS: [Slot; 2] = [
    Slot {
        used_percent: HeaderName::from_static("x-codex-primary-used-percent"),
        window_minutes: HeaderName::from_static("x-codex-primary-window-minutes"),
        reset_at: HeaderName::from_static("x-codex-primary-reset-at"),
        reset_after_seconds: HeaderName::from_static("x-codex-primary-reset-after-seconds"),
        over_secondary_limit_percent: HeaderName::from_static(
            "x-codex-primary-over-secondary-limit-percent",
        ),
    },
    Slot {
        used_percent: HeaderName::from_static("x-codex-secondary-used-percent"),
        window_minutes: HeaderName::from_static("x-codex-secondary-window-minutes"),
        reset_at: HeaderName::from_static("x-codex-secondary-reset-at"),
        reset_after_seconds: HeaderName::from_static("x-codex-secondary-reset-after-seconds"),
        over_secondary_limit_percent: HeaderName::from_static(
            "x-codex-secondary-over-secondary-limit-percent",
        ),
    },
];

const HAS_CREDITS: &str = "x-codex-credits-has-credits";
const UNLIMITED: &str = "x-codex-credits-unlimited";
const BALANCE: &str = "x-codex-credits-balance";

/// Codex: `x-codex-{primary,secondary}-{used-percent,window-minutes,reset-at}`.
pub fn from_headers(headers: &HeaderMap, now: Timestamp) -> Option<Limits> {
    let windows: Vec<Window> = SLOTS
        .iter()
        .filter_map(|slot| {
            let used = header_f64(headers, &slot.used_percent)?;
            let minutes = header_f64(headers, &slot.window_minutes);
            let reset = header_time(headers, &slot.reset_at);
            window(used, minutes.map(|m| (m * 60.0) as i64), reset)
        })
        .collect();
    let flag = |name: &'static str| match header(headers, name)? {
        v if v == "1" || v.eq_ignore_ascii_case("true") => Some(true),
        v if v == "0" || v.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    };
    let raw = header(headers, BALANCE).filter(|v| !v.is_empty());
    let balance = raw.and_then(decimal);
    let usage_credits = credits(
        flag(HAS_CREDITS),
        flag(UNLIMITED),
        balance,
        (raw.is_some() && balance.is_none())
            || workspace_limit(header(headers, "x-codex-rate-limit-reached-type")),
    );
    Limits::observed(windows, usage_credits, now)
}

fn decimal(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Workspace spending controls can deny use of a positive shared balance.
/// An ordinary `rate_limit_reached` only describes the included allowance.
fn workspace_limit(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "workspace_member_credits_depleted"
                | "workspace_owner_credits_depleted"
                | "workspace_member_usage_limit_reached"
                | "workspace_owner_usage_limit_reached"
        )
    )
}

/// ChatGPT can hide the amount of a workspace's credits. An affirmative
/// flag then suffices, but a visible zero or negative balance is spent.
fn credits(
    has_credits: Option<bool>,
    unlimited: Option<bool>,
    balance: Option<f64>,
    blocked: bool,
) -> Option<UsageCredits> {
    if has_credits.is_none() && unlimited.is_none() && balance.is_none() && !blocked {
        return None;
    }
    let unlimited = unlimited.unwrap_or(false);
    let funded = has_credits == Some(true) && balance.is_none_or(|v| v > 0.0);
    Some(UsageCredits {
        available: !blocked && (unlimited || funded),
        unlimited,
        balance,
        ..UsageCredits::default()
    })
}

/// Both /wham/usage and socket events carry a top-level `credits` object.
fn credits_from_json(body: &Value) -> Option<UsageCredits> {
    let amount = |v: &Value| v.as_f64().or_else(|| decimal(v.as_str()?));
    let status = &body["credits"];
    let balance = amount(&status["balance"]);
    let control = &body["spend_control"];
    let mut reading = credits(
        status["has_credits"].as_bool(),
        status["unlimited"].as_bool(),
        balance,
        (!status["balance"].is_null() && balance.is_none())
            || control["reached"] == true
            || workspace_limit(body["rate_limit_reached_type"]["type"].as_str()),
    )?;
    // The provider estimates two alternative uses of the same balance.
    // Malformed estimates must not affect the balance or routing.
    let messages = |value: &Value| {
        let [low, high] = value.as_array()?.as_slice() else {
            return None;
        };
        let (low, high) = (low.as_u64()?, high.as_u64()?);
        (low <= high && high > 0).then_some([low, high])
    };
    if reading.available && !reading.unlimited && balance.is_some_and(|b| b > 0.) {
        reading.approx_local_messages = messages(&status["approx_local_messages"]);
        reading.approx_cloud_messages = messages(&status["approx_cloud_messages"]);
    }
    // The account's monthly cap and the workspace's balance are separate.
    // Only show the cap when it uses the same credit units as the balance.
    let cap = &control["individual_limit"];
    if cap["unit"].is_null() || cap["unit"] == "credit" {
        reading.used = amount(&cap["used"]);
        reading.limit = amount(&cap["limit"]);
        if let Some(limit) = reading.limit {
            reading.available &= limit > reading.used.unwrap_or(0.0).max(0.0);
        }
    }
    Some(reading)
}

/// A window slot's reading, or `None` when the slot is empty. ChatGPT fills
/// a slot the plan doesn't have with zeros (Pro, which has no 5-hour
/// window, sends its second slot as 0% of 0 minutes with no reset), so,
/// like Codex, a slot counts only with some use, a length or a reset.
fn window(used: f64, seconds: Option<i64>, reset: Option<Timestamp>) -> Option<Window> {
    let seconds = seconds.filter(|s| *s > 0);
    if used == 0.0 && seconds.is_none() && reset.is_none() {
        return None;
    }
    Some(Window::new(seconds.map_or("7d", span_for), used, reset))
}

/// Removes the serving account's standing from `x-codex-{primary,secondary}-*`,
/// for the pool's to take its place.
pub fn strip_standing(headers: &mut HeaderMap) {
    for name in [
        HAS_CREDITS,
        UNLIMITED,
        BALANCE,
        "x-codex-rate-limit-reached-type",
    ] {
        headers.remove(name);
    }
    for slot in &SLOTS {
        for name in [
            &slot.used_percent,
            &slot.window_minutes,
            &slot.reset_at,
            &slot.reset_after_seconds,
            &slot.over_secondary_limit_percent,
        ] {
            headers.remove(name);
        }
    }
}

/// The pool's standing in `x-codex-{primary,secondary}-*`, shortest window
/// first, to put in place of the serving account's ([`strip_standing`]) so
/// Codex's limit display and warnings describe the pool as one account.
pub fn pool_headers(windows: &[PoolWindow], out: &mut Vec<(HeaderName, HeaderValue)>) {
    for (slot, window) in SLOTS.iter().zip(windows) {
        if let Ok(value) = HeaderValue::try_from(format!("{:.1}", window.used)) {
            out.push((slot.used_percent.clone(), value));
        }
        out.push((
            slot.window_minutes.clone(),
            HeaderValue::from(window.minutes()),
        ));
        if let Some(at) = window.resets_at {
            out.push((slot.reset_at.clone(), HeaderValue::from(at.as_second())));
        }
    }
}

/// The pool's spendable credits, in the same units as ChatGPT reported.
pub fn credit_headers(credits: &UsageCredits, out: &mut Vec<(HeaderName, HeaderValue)>) {
    let flag = |v| HeaderValue::from_static(if v { "true" } else { "false" });
    out.push((
        HeaderName::from_static(HAS_CREDITS),
        flag(credits.available),
    ));
    out.push((
        HeaderName::from_static(UNLIMITED),
        flag(credits.available && credits.unlimited),
    ));
    if let Some(balance) = credits.balance
        && let Ok(value) = HeaderValue::try_from(balance.to_string())
    {
        out.push((HeaderName::from_static(BALANCE), value));
    }
}

/// The `credits` object shared by /wham/usage and codex.rate_limits.
pub fn credit_json(credits: &UsageCredits) -> Value {
    json!({
        "has_credits": credits.available,
        "unlimited": credits.available && credits.unlimited,
        "balance": credits.balance.map(|n| n.to_string()),
    })
}

/// Replace the serving account's entire balance, including when the pool's
/// amount is hidden. Full windows can still serve on credits.
pub fn credit_event(credits: &UsageCredits, event: &mut Value) {
    let Some(event) = event.as_object_mut() else {
        return;
    };
    event.insert("credits".into(), credit_json(credits));
    // These describe only the serving workspace and may contradict the pool.
    event.remove("spend_control");
    event.remove("rate_limit_reached_type");
    if credits.available
        && let Some(limits) = event.get_mut("rate_limits").and_then(Value::as_object_mut)
    {
        limits.insert("limit_reached".into(), Value::Bool(false));
        limits.insert("allowed".into(), Value::Bool(true));
    }
}

/// The same for a `codex.rate_limits` socket event.
pub fn pool_event(windows: &[PoolWindow], event: &mut Value) {
    let Some(limits) = event.get_mut("rate_limits").and_then(Value::as_object_mut) else {
        return;
    };
    let mut slots = windows.iter();
    for slot in ["primary", "secondary"] {
        let window = slots.next().map(|w| {
            json!({
                "used_percent": (w.used * 10.0).round() / 10.0,
                "window_minutes": w.minutes(),
                "reset_at": w.resets_at.map(|at| at.as_second()),
            })
        });
        limits.insert(slot.into(), window.unwrap_or(Value::Null));
    }
    let full = windows.iter().any(|w| w.used >= 100.0);
    limits.insert("limit_reached".into(), json!(full));
    limits.insert("allowed".into(), json!(!full));
}

/// A `codex.rate_limits` event, which ChatGPT sends over WebSockets in
/// place of the rate-limit headers.
pub fn from_event(event: &Value, now: Timestamp) -> Option<Limits> {
    let limits = event.get("rate_limits");
    let windows = ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let w = limits?.get(slot).filter(|w| w.is_object())?;
            let used = w.get("used_percent")?.as_f64()?;
            let minutes = w.get("window_minutes").and_then(Value::as_f64);
            let reset = w.get("reset_at").and_then(parse_time);
            window(used, minutes.map(|m| (m * 60.0) as i64), reset)
        })
        .collect();
    Limits::observed(windows, credits_from_json(event), now)
}

/// Codex `GET /backend-api/wham/usage`. Returns the limits and the plan.
pub fn from_usage(body: &Value, now: Timestamp) -> (Limits, Option<String>) {
    let rate_limit = body.get("rate_limit");
    let windows = ["primary_window", "secondary_window", "tertiary_window"]
        .into_iter()
        .filter_map(|key| {
            let w = rate_limit?.get(key)?;
            let used = w.get("used_percent")?.as_f64()?;
            let seconds = w.get("limit_window_seconds").and_then(Value::as_i64);
            let reset = w.get("reset_at").and_then(parse_time).or_else(|| {
                let after = w.get("reset_after_seconds")?.as_i64().filter(|s| *s > 0)?;
                Some(now + SignedDuration::from_secs(after))
            });
            window(used, seconds, reset)
        })
        .collect();
    let reset_credits = body
        .pointer("/rate_limit_reset_credits/available_count")
        .and_then(Value::as_u64)
        .map(|n| n as u32);
    let plan = body
        .get("plan_type")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let limits = Limits {
        windows,
        observed_at: Some(now),
        reset_credits,
        usage_credits: credits_from_json(body),
    };
    (limits, plan)
}

/// Whether a refusal's body says the account's quota or credit is spent,
/// whatever its status: a spent Subscription Sharing limit comes as an
/// `invalid_request_error`.
pub fn names_spent(body: &[u8]) -> bool {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    spent_error(json.get("error").unwrap_or(&json))
}

fn spent_error(error: &Value) -> bool {
    ["type", "code"]
        .iter()
        .filter_map(|k| error.get(*k).and_then(Value::as_str))
        .any(crate::wire::responses::spent)
}

/// Classifies a Codex 429/402, or a 400 that [`names_spent`].
/// `usage_limit_reached` means the account is spent; its body carries
/// `resets_at` (unix seconds) or `resets_in_seconds`.
pub fn refusal(status: u16, headers: &HeaderMap, body: &[u8], now: Timestamp) -> Refusal {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let error = json.get("error").unwrap_or(&json);
    let exhausted = status == 402 || spent_error(error);
    if !exhausted {
        return Refusal::Throttled {
            until: retry_after(headers, now),
        };
    }
    let from_body = error.get("resets_at").and_then(parse_time).or_else(|| {
        let secs = error.get("resets_in_seconds")?.as_i64()?;
        Some(now + SignedDuration::from_secs(secs))
    });
    let from_headers = || {
        from_headers(headers, now)
            .and_then(|limits| limits.exhausted_until(now))
            .or_else(|| retry_after(headers, now))
    };
    Refusal::Exhausted {
        until: from_body.filter(|at| *at > now).or_else(from_headers),
        model: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;

    /// The pool's standing in place of the account's, as the proxy puts it.
    fn show(windows: &[PoolWindow], headers: &mut HeaderMap) {
        super::super::Codex.show_pool(windows, headers);
    }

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
    fn pool_headers_and_events_describe_the_pool() {
        let pool = [
            PoolWindow {
                span: "5h",
                used: 22.5,
                resets_at: Some(ts(4_000)),
            },
            PoolWindow {
                span: "7d",
                used: 35.0,
                resets_at: None,
            },
        ];
        let mut h = headers(&[
            ("x-codex-primary-used-percent", "95"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-primary-reset-at", "1234"),
            ("x-codex-secondary-used-percent", "70"),
            ("x-codex-credits-has-credits", "true"),
        ]);
        show(&pool, &mut h);
        let get = |name: &str| h.get(name).map(|v| v.to_str().unwrap());
        assert_eq!(get("x-codex-primary-used-percent"), Some("22.5"));
        assert_eq!(get("x-codex-primary-window-minutes"), Some("300"));
        assert_eq!(get("x-codex-primary-reset-at"), Some("4000"));
        assert_eq!(get("x-codex-secondary-used-percent"), Some("35.0"));
        assert_eq!(get("x-codex-secondary-window-minutes"), Some("10080"));
        assert_eq!(get("x-codex-secondary-reset-at"), None);
        assert_eq!(get("x-codex-credits-has-credits"), None);

        let mut event = json!({"type": "codex.rate_limits", "plan_type": "pro",
            "rate_limits": {"allowed": true, "limit_reached": true,
                "primary": {"used_percent": 100, "window_minutes": 300, "reset_at": 9}}});
        pool_event(&pool, &mut event);
        assert_eq!(event["rate_limits"]["primary"]["used_percent"], 22.5);
        assert_eq!(event["rate_limits"]["secondary"]["window_minutes"], 10080);
        assert_eq!(event["rate_limits"]["limit_reached"], false);
        assert_eq!(event["plan_type"], "pro");
    }

    #[test]
    fn pooled_credits_allow_a_full_window_and_replace_private_amounts() {
        let pool = [PoolWindow {
            span: "7d",
            used: 100.0,
            resets_at: None,
        }];
        for balance in [Some(47.5), None] {
            let credits = UsageCredits {
                available: true,
                balance,
                ..UsageCredits::default()
            };
            let mut out = Vec::new();
            credit_headers(&credits, &mut out);
            let h = HeaderMap::from_iter(out);
            assert_eq!(h.contains_key(BALANCE), balance.is_some());
            assert_eq!(
                from_headers(&h, ts(1)).unwrap().usage_credits.as_ref(),
                Some(&credits)
            );

            let mut event = json!({"type":"codex.rate_limits", "rate_limits":{},
                "spend_control":{"reached":true},
                "rate_limit_reached_type":{"type":"workspace_owner_usage_limit_reached"},
                "credits":{"balance":"4.5","approx_local_messages":[1, 5]}});
            pool_event(&pool, &mut event);
            credit_event(&credits, &mut event);
            assert_eq!(event["rate_limits"]["primary"]["used_percent"], 100.0);
            assert_eq!(event["rate_limits"]["allowed"], true);
            assert_eq!(event["rate_limits"]["limit_reached"], false);
            assert!(event["credits"].get("approx_local_messages").is_none());
            assert_eq!(
                event["credits"]["balance"].as_str(),
                balance.map(|_| "47.5")
            );
            assert_eq!(
                from_event(&event, ts(1)).unwrap().usage_credits.as_ref(),
                Some(&credits)
            );
        }
    }

    #[test]
    fn websocket_rate_limit_events() {
        let event = json!({"type": "codex.rate_limits", "plan_type": "pro",
            "rate_limits": {"allowed": true, "limit_reached": false,
                "primary": {"used_percent": 42, "window_minutes": 300, "reset_at": 9000},
                "secondary": {"used_percent": 7, "window_minutes": 10080, "reset_at": 99000}}});
        let limits = from_event(&event, ts(1000)).unwrap();
        let spans: Vec<(&str, f64)> = limits
            .windows
            .iter()
            .map(|w| (w.span.as_str(), w.used))
            .collect();
        assert_eq!(spans, [("5h", 42.0), ("7d", 7.0)]);
        assert_eq!(limits.windows[0].resets_at, Some(ts(9000)));
        assert!(
            from_event(
                &json!({"type": "codex.rate_limits", "rate_limits": {"primary": null}}),
                ts(0)
            )
            .is_none()
        );
    }

    #[test]
    fn codex_headers_classify_by_window_length() {
        let h = headers(&[
            ("x-codex-primary-used-percent", "29"),
            ("x-codex-primary-window-minutes", "10080"),
            ("x-codex-primary-reset-at", "5000"),
            ("x-codex-secondary-used-percent", "100"),
            ("x-codex-secondary-window-minutes", "300"),
        ]);
        let limits = from_headers(&h, ts(1000)).unwrap();
        assert_eq!(limits.windows[0].span, "7d");
        assert_eq!(limits.windows[1].span, "5h");
        assert!(limits.is_exhausted(ts(1000)));
    }

    #[test]
    fn an_empty_slot_is_no_window() {
        // What ChatGPT sends a Pro account, which has no 5-hour window.
        let pro = headers(&[
            ("x-codex-primary-used-percent", "12"),
            ("x-codex-primary-window-minutes", "10080"),
            ("x-codex-primary-reset-at", "1798325733"),
            ("x-codex-primary-reset-after-seconds", "435357"),
            ("x-codex-secondary-used-percent", "0"),
            ("x-codex-secondary-window-minutes", "0"),
            ("x-codex-secondary-reset-after-seconds", "0"),
            ("x-codex-secondary-reset-at", ""),
        ]);
        let limits = from_headers(&pro, ts(1000)).unwrap();
        let spans: Vec<&str> = limits.windows.iter().map(|w| w.span.as_str()).collect();
        assert_eq!(spans, ["7d"]);

        let event = json!({"type": "codex.rate_limits", "rate_limits": {
            "primary": {"used_percent": 12, "window_minutes": 10080, "reset_at": 9000},
            "secondary": {"used_percent": 0, "window_minutes": 0, "reset_at": null}}});
        assert_eq!(from_event(&event, ts(1000)).unwrap().windows.len(), 1);

        let usage = json!({"rate_limit": {
            "primary_window": {"used_percent": 12, "limit_window_seconds": 604800, "reset_at": 9000},
            "secondary_window": {"used_percent": 0, "limit_window_seconds": 0, "reset_after_seconds": 0}}});
        assert_eq!(from_usage(&usage, ts(1000)).0.windows.len(), 1);

        // An untouched 5-hour window is still a window: it has a length.
        let plus = headers(&[
            ("x-codex-primary-used-percent", "0"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-secondary-used-percent", "3"),
            ("x-codex-secondary-window-minutes", "10080"),
        ]);
        let spans: Vec<(String, f64)> = from_headers(&plus, ts(1000))
            .unwrap()
            .windows
            .into_iter()
            .map(|w| (w.span, w.used))
            .collect();
        assert_eq!(spans, [("5h".into(), 0.0), ("7d".into(), 3.0)]);
    }

    #[test]
    fn codex_usage_reads_windows_plan_and_reset_credits() {
        let body = json!({
            "plan_type": "pro",
            "rate_limit": {
                "allowed": true,
                "primary_window": { "used_percent": 29, "limit_window_seconds": 604800,
                                    "reset_after_seconds": 498039, "reset_at": 1791580389 },
                "secondary_window": null
            },
            "rate_limit_reset_credits": { "available_count": 3 }
        });
        let (limits, plan) = from_usage(&body, ts(0));
        assert_eq!(plan.as_deref(), Some("pro"));
        assert_eq!(limits.windows.len(), 1);
        assert_eq!(limits.windows[0].span, "7d");
        assert_eq!(limits.windows[0].resets_at, Some(ts(1791580389)));
        assert_eq!(limits.reset_credits, Some(3));
        assert_eq!(limits.usage_credits, None);
    }

    #[test]
    fn credits_survive_a_full_plan_and_are_separate_from_resets() {
        let body = json!({
            "rate_limit": {"allowed": false, "limit_reached": true,
                "primary_window": {"used_percent": 100, "limit_window_seconds": 18000}},
            "rate_limit_reset_credits": {"available_count": 2},
            "credits": {"has_credits": true, "unlimited": false, "balance": "19.125"}
        });
        let (limits, _) = from_usage(&body, ts(1));
        assert_eq!(limits.reset_credits, Some(2));
        assert_eq!(limits.windows[0].used, 100.0);
        let expected = UsageCredits {
            available: true,
            balance: Some(19.125),
            ..UsageCredits::default()
        };
        assert_eq!(limits.usage_credits.as_ref(), Some(&expected));

        // A reply can update just the balance, without any window slots.
        let h = headers(&[
            ("x-codex-credits-has-credits", "TRUE"),
            ("x-codex-credits-unlimited", "0"),
            ("x-codex-credits-balance", "19.125"),
        ]);
        let event = json!({"type":"codex.rate_limits",
            "credits":{"has_credits":true,"unlimited":false,"balance":19.125}});
        for reading in [from_headers(&h, ts(2)), from_event(&event, ts(2))] {
            let reading = reading.unwrap();
            assert!(reading.windows.is_empty());
            assert_eq!(reading.usage_credits.as_ref(), Some(&expected));
        }
    }

    #[test]
    fn approximate_messages_follow_the_balance_and_never_become_a_grant() {
        let mut body = json!({"credits": {"has_credits": true, "balance": "400",
            "approx_local_messages": [100, 520], "approx_cloud_messages": [16, 100]}});
        let (mut limits, _) = from_usage(&body, ts(0));
        let c = limits.usage_credits.as_ref().unwrap();
        assert_eq!(c.approx_local_messages, Some([100, 520]));
        assert_eq!(c.approx_cloud_messages, Some([16, 100]));
        assert_eq!(c.granted, None);
        assert!(credit_json(c).get("approx_local_messages").is_none());

        for (balance, expected) in [("400", Some([100, 520])), ("398", None)] {
            let h = headers(&[
                ("x-codex-credits-has-credits", "1"),
                ("x-codex-credits-balance", balance),
            ]);
            limits.merge(from_headers(&h, ts(1)).unwrap());
            assert_eq!(
                limits.usage_credits.as_ref().unwrap().approx_local_messages,
                expected
            );
        }
        body["credits"]["approx_local_messages"] = json!([42, 2]);
        body["credits"]["approx_cloud_messages"] = json!([1, 3, 7]);
        let c = from_usage(&body, ts(2)).0.usage_credits.unwrap();
        assert!(c.available);
        assert_eq!(
            (c.approx_local_messages, c.approx_cloud_messages),
            (None, None)
        );
    }

    #[test]
    fn credit_availability_respects_balance_and_workspace_controls() {
        let event = json!({"type":"codex.rate_limits",
            "credits":{"has_credits":true,"unlimited":false,"balance":null}});
        let hidden = from_event(&event, ts(0)).unwrap().usage_credits.unwrap();
        assert!(hidden.available);
        assert_eq!(hidden.balance, None);
        let h = headers(&[
            ("x-codex-credits-has-credits", "false"),
            ("x-codex-credits-unlimited", "1"),
        ]);
        let unlimited = from_headers(&h, ts(0)).unwrap().usage_credits.unwrap();
        assert!(unlimited.available && unlimited.unlimited);

        for status in [
            json!({"has_credits":true,"balance":"0"}),
            json!({"has_credits":true,"balance":-0.1}),
            json!({"has_credits":true,"balance":"NaN"}),
            json!({"has_credits":false,"balance":"12"}),
            json!({"balance":"12"}),
        ] {
            let (limits, _) = from_usage(&json!({"credits":status}), ts(1));
            assert!(!limits.usage_credits.unwrap().available);
        }
        let capped = json!({"credits":{"has_credits":true,"unlimited":false,"balance":"12"},
            "spend_control":{"reached":true,"individual_limit":{"unit":"credit","used":"10","limit":"10"}}});
        let reading = from_usage(&capped, ts(1)).0.usage_credits.unwrap();
        assert!(!reading.available);
        assert_eq!((reading.used, reading.limit), (Some(10.0), Some(10.0)));
        let mut capped = capped;
        capped["spend_control"]["reached"] = Value::Null;
        assert!(!from_usage(&capped, ts(1)).0.has_usage_credits());
        let mut h = h;
        h.insert(
            "x-codex-rate-limit-reached-type",
            HeaderValue::from_static("workspace_member_usage_limit_reached"),
        );
        assert!(
            !from_headers(&h, ts(1))
                .unwrap()
                .usage_credits
                .unwrap()
                .available
        );
    }

    #[test]
    fn codex_usage_limit_uses_body_reset() {
        let body = br#"{"error":{"type":"usage_limit_reached","message":"x","resets_at":4000,"plan_type":"pro"}}"#;
        let absolute = refusal(429, &HeaderMap::new(), body, ts(1000));
        assert_eq!(
            absolute,
            Refusal::Exhausted {
                until: Some(ts(4000)),
                model: None
            }
        );
        let relative = br#"{"error":{"type":"usage_limit_reached","resets_in_seconds":60}}"#;
        assert_eq!(
            refusal(429, &HeaderMap::new(), relative, ts(1000)),
            Refusal::Exhausted {
                until: Some(ts(1060)),
                model: None
            }
        );
    }

    #[test]
    fn a_spent_credit_balance_is_exhaustion_by_type_or_code() {
        for body in [
            &br#"{"error":{"type":"insufficient_quota","code":"credit_balance_exhausted"}}"#[..],
            br#"{"error":{"type":"billing_error","code":"credit_balance_exhausted"}}"#,
        ] {
            assert!(matches!(
                refusal(429, &HeaderMap::new(), body, ts(0)),
                Refusal::Exhausted { .. }
            ));
        }
    }

    #[test]
    fn a_spent_subscription_sharing_limit_is_exhaustion() {
        let body = br#"{"error":{"message":"The ChatGPT user has reached their Subscription Sharing usage limit.","type":"invalid_request_error","param":null,"code":"subscription_sharing_usage_limit_exceeded","resets_in_seconds":600}}"#;
        assert!(names_spent(body));
        assert_eq!(
            refusal(400, &HeaderMap::new(), body, ts(1000)),
            Refusal::Exhausted {
                until: Some(ts(1600)),
                model: None
            }
        );
        assert!(!names_spent(
            br#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded"}}"#
        ));
    }

    #[test]
    fn codex_rate_limit_is_throttling() {
        let body = br#"{"error":{"type":"rate_limit_exceeded"}}"#;
        assert!(matches!(
            refusal(429, &HeaderMap::new(), body, ts(0)),
            Refusal::Throttled { .. }
        ));
    }

    #[test]
    fn codex_capacity_waits_for_retry_after() {
        // A turn refused while the account's allowance is untouched.
        let body = br#"{"error":{"type":"rate_limit_error","code":"turn_rate_limit_exceeded","message":"Codex is at capacity, please try again later"}}"#;
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("256"));
        assert_eq!(
            refusal(429, &headers, body, ts(1000)),
            Refusal::Throttled {
                until: Some(ts(1256))
            }
        );
    }
}
