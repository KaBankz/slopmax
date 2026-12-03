//! API bugs fixed so far, restated as the general rule each broke and
//! checked over generated inputs. Each property names its fix's commit.

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::requests::AddAccount;
use crate::settings::{LIVE, LiveKind, LivePatch, LiveValue};

/// An `AddAccount` as the dashboard sends it, its fields in any order.
fn add_account() -> impl Strategy<Value = Vec<(String, Value)>> {
    let text = "[ -~]{0,16}";
    prop_oneof![
        (
            prop::sample::select(vec![
                "claude",
                "codex",
                "anthropic",
                "openai",
                "xai",
                "compat"
            ]),
            text,
            prop::option::of(text)
        )
            .prop_map(|(provider, key, label)| {
                let mut fields = vec![
                    ("_tag".to_owned(), json!("Key")),
                    ("provider".to_owned(), json!(provider)),
                    ("key".to_owned(), json!(key)),
                ];
                fields.extend(label.map(|l| ("label".to_owned(), json!(l))));
                fields
            }),
        (
            text,
            prop::option::of(prop::sample::select(vec!["chat", "responses", "messages"])),
            prop::option::of(prop::collection::vec(text, 0..3)),
            prop::option::of(text),
            prop::option::of(text)
        )
            .prop_map(|(url, dialect, models, key, label)| {
                let mut fields = vec![
                    ("_tag".to_owned(), json!("Endpoint")),
                    ("url".to_owned(), json!(url)),
                ];
                fields.extend(dialect.map(|d| ("dialect".to_owned(), json!(d))));
                fields.extend(models.map(|m| ("models".to_owned(), json!(m))));
                fields.extend(key.map(|k| ("key".to_owned(), json!(k))));
                fields.extend(label.map(|l| ("label".to_owned(), json!(l))));
                fields
            }),
    ]
}

fn object(fields: &[(String, Value)]) -> String {
    let parts: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{v}", json!(k)))
        .collect();
    format!("{{{}}}", parts.join(","))
}

proptest! {
    /// 1a957ae: the tagged unions' one-pass decoder first buffered through
    /// a map that kept only the last of a doubled key, so `POST /accounts`
    /// with `url` twice was taken instead of refused. Any tagged union
    /// reads back what was written, in any field order, and a field (or
    /// the tag) given twice is refused.
    #[test]
    fn tagged_unions_read_back_and_refuse_doubled_fields(
        mut fields in add_account(),
        order in any::<prop::sample::Index>(),
        doubled in any::<prop::sample::Index>(),
    ) {
        let tag = fields.remove(0);
        fields.insert(order.index(fields.len() + 1), tag);
        let text = object(&fields);
        let read: AddAccount = serde_json::from_str(&text).map_err(|e| TestCaseError::fail(format!("{text}: {e}")))?;
        let again: AddAccount = serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
        prop_assert_eq!(&again, &read);

        let mut twice = fields.clone();
        let copy = twice[doubled.index(twice.len())].clone();
        twice.push(copy);
        let text = object(&twice);
        prop_assert!(serde_json::from_str::<AddAccount>(&text).is_err(), "{} was read", text);
    }

    /// f161286: a minute setting too large for config.toml (a signed
    /// 64-bit integer) was written there as -1. Every minute count it can
    /// hold is taken as given, from the command line or the API, and none
    /// past it is.
    #[test]
    fn minute_settings_hold_exactly_what_config_toml_can(
        minutes in prop_oneof![any::<u64>(), 0u64..1000, (i64::MAX as u64 - 2)..=(i64::MAX as u64 + 2)],
        which in any::<prop::sample::Index>(),
    ) {
        let settings: Vec<_> = LIVE.iter().filter(|l| matches!(l.kind, LiveKind::Minutes)).collect();
        let live = settings[which.index(settings.len())];
        let fits = minutes <= i64::MAX as u64 && minutes >= live.least;
        for patch in [
            LivePatch::parse(live.toml, &minutes.to_string()),
            LivePatch::from_json(format!("{{\"{}\":{minutes}}}", live.name).as_bytes()),
        ] {
            match patch {
                Ok(patch) => {
                    prop_assert!(fits, "{} = {} was taken", live.name, minutes);
                    let changes = patch.changes();
                    prop_assert_eq!(changes.len(), 1);
                    prop_assert!(matches!(changes[0].1, LiveValue::Minutes(n) if n == minutes));
                }
                Err(_) => prop_assert!(!fits, "{} = {} was refused", live.name, minutes),
            }
        }
    }
}
