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
    let grants = grants(body, currency, minor);
    credits.granted = grants.as_ref().map(|g| g.total / scale);
    credits.non_promo_used = grants.and_then(|g| g.non_promo_used).map(|v| v / scale);
    credits.available &= minor > 0.0;
}

struct Grants {
    total: f64,
    non_promo_used: Option<f64>,
}

/// Sum only the grants that back the current balance. A missing or
/// incomplete breakdown cannot tell us the original amount. Claude can
/// round each line down by one minor unit compared with the aggregate.
fn grants(body: &Value, currency: &str, balance: f64) -> Option<Grants> {
    let mut granted = 0.0;
    let mut remaining = 0.0;
    let mut promo = 0.0;
    let mut promo_used = 0.0;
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
            if key == "promo_tranches" {
                promo += amount;
                promo_used += amount - left;
            }
            count += 1;
        }
    }
    if !granted.is_finite()
        || granted <= 0.0
        || !(0.0..=granted).contains(&balance)
        || (remaining - balance).abs() > f64::from(count)
    {
        return None;
    }
    // With a single funding source the aggregate is more precise. With
    // both, a rounding difference cannot be assigned to either source.
    let non_promo_used = if promo == 0.0 {
        Some(granted - balance)
    } else if promo == granted {
        Some(0.0)
    } else if remaining == balance {
        Some(granted - balance - promo_used)
    } else {
        None
    };
    Some(Grants {
        total: granted,
        non_promo_used,
    })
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
        assert_eq!(credit.non_promo_used, None);
        assert_eq!((credit.used, credit.limit), (Some(1.0), Some(500.0)));
        assert!(credit.available);
        // 5.45 in non-promotional credits and 2.00 in promotions.
        body["balance"]["credits"]["amount_minor"] = json!(9255);
        body["promo_tranches"][0]["remaining_amount_minor_units"] = json!(800);
        apply(&mut credit, &body);
        assert_eq!(credit.non_promo_used, Some(5.45));
        // A partial breakdown can still give the balance but no total.
        body["promo_tranches"] = json!([]);
        apply(&mut credit, &body);
        assert_eq!((credit.granted, credit.balance), (None, Some(92.55)));
        assert_eq!(credit.non_promo_used, None);
    }

    #[test]
    fn promotional_credits_do_not_count_as_paid_use() {
        let mut c = usd();
        apply(
            &mut c,
            &json!({"currency":"USD", "amount":650, "tranches":[], "promo_tranches":[
               {"currency":"USD","granted_amount_minor_units":1000,"remaining_amount_minor_units":650}
            ]}),
        );
        assert_eq!(c.non_promo_used, Some(0.));
        assert_eq!(c.balance, Some(6.50));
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
