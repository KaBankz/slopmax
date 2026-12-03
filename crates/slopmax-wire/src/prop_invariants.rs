//! The invariants the proxy takes from the wire formats without checking,
//! held to property tests and exhaustive checks over small domains:
//! nothing is translated into Anthropic's format, byte-level edits change
//! only their value, the scanner is total, and tool calls streamed from a
//! Chat upstream reach the client as they were made. `kani_proofs.rs`
//! proves the token arithmetic.

use std::collections::HashSet;

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::Dialect;
use crate::chat::events::Events;
use crate::ir::{Call, Event, ToolKind};
use crate::rawjson::{self, Seg};
use crate::translate;

fn cases(default: u32) -> ProptestConfig {
    ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default),
    )
}

const DIALECTS: [Dialect; 3] = [Dialect::Messages, Dialect::Responses, Dialect::Chat];

/// Nothing is ever translated into Anthropic's format, and every pair
/// `can_translate` allows has an encoder: exhaustive over the formats.
#[test]
fn nothing_translates_into_messages_and_every_lane_encodes() {
    let body =
        json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "input": "hi"});
    for client in DIALECTS {
        assert!(
            !translate::can_translate(client, client),
            "{client:?} to itself"
        );
        assert!(!translate::can_translate(client, Dialect::Messages));
        let request = translate::decode(client, body.to_string().as_bytes()).unwrap();
        for upstream in DIALECTS {
            if translate::can_translate(client, upstream) {
                let encoded = translate::encode(upstream, &request);
                assert!(encoded.is_object(), "{client:?} to {upstream:?}");
            }
        }
    }
}

/// Every text of up to five characters from JSON's punctuation (and a
/// letter, a digit, a space): the scanner answers without panicking, never
/// calls a valid object anything else, and finds a member where serde_json
/// does. Exhaustive: 11 symbols, 177,156 texts.
#[test]
fn the_scanner_is_total_and_exact_on_every_short_text() {
    const SYMBOLS: &[u8] = b"{}[]\":,\\a1 ";
    let mut text = Vec::with_capacity(5);
    let mut checked = 0;
    for len in 0..=5u32 {
        for mut n in 0..SYMBOLS.len().pow(len) {
            text.clear();
            for _ in 0..len {
                text.push(SYMBOLS[n % SYMBOLS.len()]);
                n /= SYMBOLS.len();
            }
            let object = rawjson::is_object(&text);
            let found = rawjson::find(&text, &[Seg::Key("a")]);
            let _ = rawjson::find(&text, &[Seg::Index(0)]);
            let _ = rawjson::elements(&text, &[]);
            let _ = rawjson::find_str(&text, &[Seg::Key("a")]);
            if let Ok(Value::Object(members)) = serde_json::from_slice::<Value>(&text) {
                assert!(object, "{:?}", String::from_utf8_lossy(&text));
                let expected = members.get("a").cloned();
                let read = found.map(|r| serde_json::from_slice::<Value>(&text[r]).unwrap());
                assert_eq!(read, expected, "{:?}", String::from_utf8_lossy(&text));
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 177_156);
}

/// A server that sends each tool call whole and without an index (Gemini's
/// OpenAI-compatible API does) put both at position 0, and the two were
/// merged into one call: the second's id, both names run together, both
/// argument objects back to back.
#[test]
fn whole_calls_without_an_index_stay_apart() {
    let mut events = Events::new(HashSet::new());
    let mut out = Vec::new();
    for (id, name) in [("a", "read"), ("b", "write")] {
        let chunk = json!({"choices": [{"delta": {"tool_calls": [
            {"id": id, "type": "function", "function": {"name": name, "arguments": "{}"}}
        ]}}]});
        events.feed(&chunk, &mut out);
    }
    events.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        &mut out,
    );
    events.finish(&mut out);
    let calls: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            Event::Call(call) => Some((call.id.as_str(), call.name.as_str(), call.input.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [("a", "read", "{}"), ("b", "write", "{}")]);
}

/// Whole calls without an index, several to a chunk and over several
/// chunks, come out in the order they were sent.
#[test]
fn whole_calls_without_an_index_keep_their_order() {
    let mut events = Events::new(HashSet::new());
    let mut out = Vec::new();
    for pair in [["a", "b"], ["c", "d"], ["e", "f"]] {
        let calls: Vec<Value> = pair
            .iter()
            .map(|id| json!({"id": id, "type": "function", "function": {"name": id, "arguments": "{}"}}))
            .collect();
        events.feed(
            &json!({"choices": [{"delta": {"tool_calls": calls}}]}),
            &mut out,
        );
    }
    events.feed(
        &json!({"choices": [{"delta": {"tool_calls": [
            {"id": "g", "type": "function", "function": {"name": "g", "arguments": "{}"}}
        ]}}]}),
        &mut out,
    );
    events.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        &mut out,
    );
    events.finish(&mut out);
    let ids: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            Event::Call(call) => Some(call.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e", "f", "g"]);
}

/// A fragment that carries an id but no name continues the call gathering
/// at its index, so a server that stamps a fresh id on every argument delta
/// still gives one call, not one per fragment.
#[test]
fn argument_deltas_with_their_own_ids_stay_one_call() {
    let mut events = Events::new(HashSet::new());
    let mut out = Vec::new();
    let chunks = [
        json!({"index": 0, "id": "a", "type": "function", "function": {"name": "read", "arguments": ""}}),
        json!({"index": 0, "id": "a2", "function": {"arguments": "{\"path\":"}}),
        json!({"index": 0, "id": "a3", "function": {"arguments": "\"x\"}"}}),
    ];
    for call in chunks {
        events.feed(
            &json!({"choices": [{"delta": {"tool_calls": [call]}}]}),
            &mut out,
        );
    }
    events.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        &mut out,
    );
    events.finish(&mut out);
    let calls: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            Event::Call(call) => Some((call.name.as_str(), call.input.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [("read", "{\"path\":\"x\"}")]);
}

/// Tool calls with distinct ids, names, and argument texts.
fn calls() -> impl Strategy<Value = Vec<Call>> {
    prop::collection::vec(("[a-z_]{1,8}", "\\PC{0,24}"), 1..5).prop_map(|calls| {
        calls
            .into_iter()
            .enumerate()
            .map(|(i, (name, arguments))| Call {
                id: format!("call_{i}"),
                name,
                input: serde_json::to_string(&json!({ "x": arguments })).unwrap(),
                kind: ToolKind::Function,
            })
            .collect()
    })
}

/// The calls the decoder passes on, at the end of the answer.
fn decoded(chunks: &[Value]) -> Vec<Call> {
    let mut events = Events::new(HashSet::new());
    let mut out = Vec::new();
    for chunk in chunks {
        events.feed(&json!({"choices": [{"delta": chunk}]}), &mut out);
    }
    events.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        &mut out,
    );
    events.finish(&mut out);
    out.into_iter()
        .filter_map(|e| match e {
            Event::Call(call) => Some(call),
            _ => None,
        })
        .collect()
}

/// The byte offsets of `text`'s characters, as places it may be split.
fn split(text: &str, cuts: &[prop::sample::Index]) -> Vec<String> {
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let mut at: Vec<usize> = cuts.iter().map(|c| bounds[c.index(bounds.len())]).collect();
    at.extend([0, text.len()]);
    at.sort_unstable();
    at.dedup();
    at.windows(2).map(|w| text[w[0]..w[1]].to_owned()).collect()
}

proptest! {
    #![proptest_config(cases(256))]

    /// Calls streamed the usual way (an index on every fragment, the id
    /// and name on the first, the arguments in pieces, the calls' pieces
    /// interleaved) come out as they were made, in order.
    #[test]
    fn streamed_calls_come_out_whole(
        calls in calls(),
        cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
        order in any::<u64>(),
    ) {
        let mut pieces: Vec<Vec<Value>> = calls
            .iter()
            .enumerate()
            .map(|(i, call)| {
                let parts = split(&call.input, &cuts);
                let mut out = vec![json!({"index": i, "id": call.id, "type": "function",
                    "function": {"name": call.name, "arguments": ""}})];
                out.extend(parts.into_iter().map(|p| json!({"index": i, "function": {"arguments": p}})));
                out
            })
            .collect();
        // Interleave the calls' fragments, each call's in its own order.
        let mut chunks = Vec::new();
        let mut pick = order;
        while pieces.iter().any(|p| !p.is_empty()) {
            let live: Vec<usize> = (0..pieces.len()).filter(|&i| !pieces[i].is_empty()).collect();
            let i = live[(pick % live.len() as u64) as usize];
            pick = pick.rotate_left(7) ^ 0x9E37_79B9_7F4A_7C15;
            chunks.push(json!({"tool_calls": [pieces[i].remove(0)]}));
        }
        prop_assert_eq!(decoded(&chunks), calls);
    }

    /// Calls each sent whole, with no index, one per chunk or all in one:
    /// each comes out once, as made.
    #[test]
    fn whole_calls_without_indexes_come_out_apart(calls in calls(), together in any::<bool>()) {
        let whole: Vec<Value> = calls
            .iter()
            .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.input}}))
            .collect();
        let chunks: Vec<Value> = if together {
            vec![json!({"tool_calls": whole})]
        } else {
            whole.into_iter().map(|c| json!({"tool_calls": [c]})).collect()
        };
        prop_assert_eq!(decoded(&chunks), calls);
    }

    /// Forward, don't rewrite: putting a new value in for a member changes
    /// those bytes alone, and the body reads as before but for that value.
    #[test]
    fn an_edit_changes_only_its_value(
        members in prop::collection::vec(("[a-z]{1,3}", any::<i32>(), "\\PC{0,8}", any::<bool>()), 1..6),
        pretty in any::<bool>(),
        target in any::<prop::sample::Index>(),
        new in "\\PC{0,12}",
    ) {
        let mut doc = serde_json::Map::new();
        for (key, n, s, nested) in &members {
            let value = if *nested { json!({ "inner": [n, s] }) } else { json!(s) };
            doc.insert(key.clone(), value);
        }
        let body = if pretty { serde_json::to_vec_pretty(&doc) } else { serde_json::to_vec(&doc) }.unwrap();
        let key = doc.keys().nth(target.index(doc.len())).unwrap().clone();
        let range = rawjson::find(&body, &[Seg::Key(&key)]).unwrap();
        let with = serde_json::to_vec(&new).unwrap();
        let edited = rawjson::splice(&body, range.clone(), &with);
        prop_assert_eq!(&edited[..range.start], &body[..range.start]);
        prop_assert_eq!(&edited[range.start + with.len()..], &body[range.end..]);
        let mut expected = doc.clone();
        expected.insert(key, json!(new));
        let read: serde_json::Map<String, Value> = serde_json::from_slice(&edited).unwrap();
        prop_assert_eq!(read, expected);
    }
}
