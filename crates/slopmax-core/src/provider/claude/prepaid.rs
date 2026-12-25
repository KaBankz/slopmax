//! Claude's prepaid usage credits. The usage endpoint reports the monthly
//! spending cap and may omit the actual balance. Only the organization
//! that owns this login can supply its credit purchases and grants.

use std::time::Duration;

use serde_json::Value;

use super::{API, limits, oauth};
use crate::account::Account;
use crate::ids;
use crate::limits::UsageCredits;
use crate::net::Client;

/// Some organization members can read usage but cannot read billing.
/// Missing permissions or a failed lookup must leave the usage poll intact.
pub(super) async fn read(http: &Client, account: &Account, credits: &mut UsageCredits) {
    let Some(org) = account.org_id.as_deref().filter(|id| ids::is_uuid(id)) else {
        return;
    };
    let response = http
        .get(format!(
            "{API}/api/oauth/organizations/{org}/prepaid/credits"
        ))
        .bearer_auth(&account.tokens.access_token)
        .header("anthropic-beta", oauth::OAUTH_BETA)
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    if let Ok(response) = response
        && response.status().is_success()
        && let Ok(body) = response.json::<Value>().await
    {
        apply(credits, &body);
    }
}

fn apply(credits: &mut UsageCredits, body: &Value) {
    let money = limits::money_object(&body["balance"]);
    let Some(currency) = money["currency"]
        .as_str()
        .or_else(|| body["currency"].as_str())
    else {
        return;
    };
    if !credits
        .currency
        .as_ref()
        .is_some_and(|c| c.eq_ignore_ascii_case(currency))
    {
        return;
    }
    // The top-level balance_credits is rounded to whole units. The
    // precise amount is in minor units, also called amount on older replies.
    let minor = money.get("amount_minor").unwrap_or(&body["amount"]);
    let (Some(minor), Some(scale)) = (minor.as_f64(), limits::scale(&money["exponent"])) else {
        return;
    };
    credits.balance = Some(minor / scale);
    credits.granted = granted(body, currency, minor).map(|total| total / scale);
    credits.available &= minor > 0.0;
}

/// Sum only the grants that back the current balance. A missing or
/// incomplete breakdown cannot tell us the original amount. Claude can
/// round each line down by one minor unit compared with the aggregate.
fn granted(body: &Value, currency: &str, balance: f64) -> Option<f64> {
    let mut granted = 0.0;
    let mut remaining = 0.0;
    let mut count = 0;
    for key in ["tranches", "promo_tranches"] {
        if body[key].is_null() {
            continue;
        }
        for grant in body[key].as_array()? {
            if !grant["currency"].as_str()?.eq_ignore_ascii_case(currency) {
                return None;
            }
            let amount = grant["granted_amount_minor_units"].as_f64()?;
            let left = grant["remaining_amount_minor_units"].as_f64()?;
            if !(0.0..=amount).contains(&left) {
                return None;
            }
            granted += amount;
            remaining += left;
            count += 1;
        }
    }
    (granted.is_finite()
        && granted > 0.0
        && granted >= balance
        && (remaining - balance).abs() <= f64::from(count))
    .then_some(granted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usd() -> UsageCredits {
        UsageCredits {
            available: true,
            currency: Some("USD".into()),
            used: Some(1.0),
            limit: Some(500.0),
            ..Default::default()
        }
    }

    #[test]
    fn purchases_and_promotions_back_the_precise_balance() {
        let mut credit = usd();
        let mut body = json!({
            "currency":"USD", "amount": 9456, "balance_credits":94,
            "balance":{"credits":{"amount_minor":9456, "exponent":2}, "money":null},
            "tranches":[{"currency":"USD","granted_amount_minor_units":9000,
                "remaining_amount_minor_units":8455}],
            "promo_tranches":[{"currency":"USD","granted_amount_minor_units":1000,
                "remaining_amount_minor_units":1000}]
        });
        apply(&mut credit, &body);
        assert_eq!((credit.granted, credit.balance), (Some(100.0), Some(94.56)));
        assert_eq!((credit.used, credit.limit), (Some(1.0), Some(500.0)));
        assert!(credit.available);
        // A partial breakdown can still give the balance but no total.
        body["promo_tranches"] = json!([]);
        apply(&mut credit, &body);
        assert_eq!((credit.granted, credit.balance), (None, Some(94.56)));
    }

    #[test]
    fn prepaid_never_enables_an_account_or_confuses_currencies() {
        let mut credit = usd();
        credit.available = false;
        for bad in [
            json!({"amount": 1000, "currency": "EUR"}),
            json!({"currency":"USD", "balance_credits":20}),
            json!({"balance":{"money":{"amount_minor":999,"currency":"USD","exponent":-1}}}),
        ] {
            apply(&mut credit, &bad);
            assert!(credit.balance.is_none());
        }
        apply(&mut credit, &json!({"amount": 2050, "currency": "USD"}));
        assert_eq!(credit.balance, Some(20.5));
        assert!(!credit.available);
        let mut yen = UsageCredits {
            currency: Some("JPY".into()),
            ..usd()
        };
        apply(
            &mut yen,
            &json!({"balance":{"money":{"amount_minor":2050,"currency":"JPY","exponent":0}}}),
        );
        assert_eq!(yen.balance, Some(2050.0));
    }

    #[test]
    fn empty_prepaid_balance_stays_empty_through_a_status_only_header() {
        let mut credit = usd();
        apply(&mut credit, &json!({"amount":0,"currency":"USD"}));
        assert_eq!(credit.balance, Some(0.0));
        assert!(!credit.available);
        let mut limits = crate::limits::Limits {
            usage_credits: Some(credit),
            ..Default::default()
        };
        limits.merge(crate::limits::Limits {
            usage_credits: Some(UsageCredits {
                available: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(!limits.has_usage_credits());
    }
}
