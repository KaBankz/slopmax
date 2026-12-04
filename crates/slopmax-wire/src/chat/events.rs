//! A Chat Completions stream from upstream, read as answer events.
//!
//! Text and reasoning pass on as they arrive. Tool calls stream as argument
//! fragments, possibly several at once; they are gathered and passed on
//! whole when the answer ends, with the finish reason and usage (which
//! comes in a chunk of its own after the last choice).

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use crate::Usage;
use crate::ir::{Call, Event, Failure, Stop, ToolKind};

#[derive(Debug, Default)]
struct Partial {
    id: String,
    name: String,
    arguments: String,
}

/// Reads one answer's chunks.
#[derive(Debug, Default)]
pub struct Events {
    /// Tools the client declared as freeform, whose calls carry
    /// `{"input": …}` here.
    freeform: HashSet<String>,
    /// Calls by the round they came in, then their index: a server that
    /// sends each call whole and without an index starts a new round at
    /// every chunk's position 0, so the calls keep the order they came in.
    calls: BTreeMap<(u32, u64), Partial>,
    /// The latest round a call started in.
    round: u32,
    /// The round of the latest call at each index.
    latest: BTreeMap<u64, u32>,
    finish: Option<String>,
    usage: Option<Usage>,
    done: bool,
}

impl Events {
    pub fn new(freeform: HashSet<String>) -> Self {
        Self {
            freeform,
            ..Self::default()
        }
    }

    /// Reads one chunk.
    pub fn feed(&mut self, chunk: &Value, out: &mut Vec<Event>) {
        if chunk.get("error").is_some_and(|e| !e.is_null()) {
            self.done = true;
            out.push(Event::Error(failure(chunk)));
            return;
        }
        if let Some(usage) = chunk.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(read_usage(usage));
        }
        let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            return;
        };
        let delta = choice.get("delta").or_else(|| choice.get("message"));
        if let Some(delta) = delta {
            self.delta(delta, out);
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(reason.to_owned());
        }
    }

    fn delta(&mut self, delta: &Value, out: &mut Vec<Event>) {
        // Servers name the thinking differently, and some send it under two
        // names at once, so only the first name with text counts.
        let reasoning = ["reasoning_content", "reasoning", "reasoning_details"]
            .into_iter()
            .map(|key| text_of(delta.get(key)))
            .find(|text| !text.is_empty());
        let separate_reasoning = reasoning.is_some();
        if let Some(text) = reasoning {
            out.push(Event::Reasoning(text));
        }
        match delta.get("content") {
            Some(Value::String(text)) if !text.is_empty() => {
                out.push(Event::Text(text.clone()));
            }
            // Some servers, Mistral's among them, send typed parts instead:
            // the thinking, then the text, in one chunk or across several.
            Some(Value::Array(parts)) => {
                for part in parts {
                    part_event(part, separate_reasoning, out);
                }
            }
            _ => {}
        }
        // A model that declines says why under `refusal`, not `content`.
        if let Some(Value::String(refusal)) = delta.get("refusal")
            && !refusal.is_empty()
        {
            out.push(Event::Text(refusal.clone()));
        }
        let calls = delta.get("tool_calls").and_then(Value::as_array);
        for (position, call) in calls.into_iter().flatten().enumerate() {
            let index = call
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(position as u64);
            let id = call.get("id").and_then(Value::as_str);
            let name = call.pointer("/function/name").and_then(Value::as_str);
            // Another id and a name where a call is already gathering is
            // another call: servers that send each call whole and without
            // an index (Gemini's among them) put every one at position 0.
            // A fragment without a name continues the call, whatever id it
            // carries.
            let starts = name.is_some_and(|name| !name.is_empty());
            let held = self
                .latest
                .get(&index)
                .and_then(|&round| Some(((round, index), self.calls.get(&(round, index))?)));
            let key = match held {
                Some(((round, _), held))
                    if starts
                        && id.is_some_and(|id| {
                            !id.is_empty() && !held.id.is_empty() && id != held.id
                        }) =>
                {
                    self.round = self.round.max(round.saturating_add(1));
                    (self.round, index)
                }
                Some((key, _)) => key,
                None => (self.round, index),
            };
            self.latest.insert(index, key.0);
            let partial = self.calls.entry(key).or_default();
            if let Some(id) = id {
                partial.id = id.to_owned();
            }
            if let Some(name) = name {
                partial.name.push_str(name);
            }
            if let Some(arguments) = call.pointer("/function/arguments").and_then(Value::as_str) {
                partial.arguments.push_str(arguments);
            }
        }
    }

    /// Called at `[DONE]` or the end of the body: passes on the calls and
    /// the end of the answer.
    pub fn finish(&mut self, out: &mut Vec<Event>) {
        if self.done {
            return;
        }
        self.done = true;
        for (_, call) in std::mem::take(&mut self.calls) {
            out.push(Event::Call(self.call(call)));
        }
        let Some(reason) = self.finish.take() else {
            out.push(Event::Error(Failure {
                status: 502,
                message: "the upstream stream ended before the answer finished".into(),
            }));
            return;
        };
        let stop = match reason.as_str() {
            "length" => Stop::Length,
            "tool_calls" | "function_call" => Stop::ToolUse,
            "content_filter" => Stop::Filtered,
            _ => Stop::End,
        };
        out.push(Event::Done {
            stop,
            usage: self.usage.take().unwrap_or(Usage {
                requests: 1,
                ..Usage::default()
            }),
        });
    }

    fn call(&self, partial: Partial) -> Call {
        let id = if partial.id.is_empty() {
            format!("call_{}", slopmax_common::ids::token())
        } else {
            partial.id
        };
        if self.freeform.contains(&partial.name) {
            let input = serde_json::from_slice::<Value>(partial.arguments.as_bytes())
                .ok()
                .and_then(|v| v.get("input")?.as_str().map(str::to_owned))
                .unwrap_or(partial.arguments);
            return Call {
                id,
                name: partial.name,
                input,
                kind: ToolKind::Freeform,
            };
        }
        // A call to a tool without parameters may stream no arguments.
        let input = if partial.arguments.trim().is_empty() {
            "{}".to_owned()
        } else {
            partial.arguments
        };
        Call {
            id,
            name: partial.name,
            input,
            kind: ToolKind::Function,
        }
    }
}

/// One typed part of a message's content. Thinking also sent under
/// `reasoning_content` and the like was already passed on from there.
fn part_event(part: &Value, separate_reasoning: bool, out: &mut Vec<Event>) {
    let event = match part {
        Value::String(text) => Event::Text(text.clone()),
        _ => match part.get("type").and_then(Value::as_str).unwrap_or("") {
            "thinking" | "reasoning" | "thought" | "reasoning.text" | "reasoning_text" => {
                if separate_reasoning {
                    return;
                }
                let text = ["thinking", "reasoning", "reasoning_content", "text"]
                    .into_iter()
                    .map(|key| text_of(part.get(key)))
                    .find(|text| !text.is_empty())
                    .unwrap_or_default();
                Event::Reasoning(text)
            }
            "text" | "output_text" => Event::Text(text_of(part.get("text"))),
            "refusal" => Event::Text(text_of(part.get("refusal").or_else(|| part.get("text")))),
            // Images and the like have no place in a text answer.
            _ => return,
        },
    };
    if !matches!(&event, Event::Text(text) | Event::Reasoning(text) if text.is_empty()) {
        out.push(event);
    }
}

/// The text in a string, a `{"text": …}` part, or a list of either.
fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items.iter().map(|item| text_of(Some(item))).collect(),
        Some(Value::Object(object)) => object
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// The events of a whole (unstreamed) completion.
pub fn whole(completion: &Value, freeform: HashSet<String>) -> Vec<Event> {
    let mut events = Events::new(freeform);
    let mut out = Vec::new();
    events.feed(completion, &mut out);
    events.finish(&mut out);
    out
}

/// Usage with cached tokens split out of `prompt_tokens`. Some gateways
/// name the counts as Responses does (`input_tokens`, `output_tokens` and
/// `input_tokens_details`); those count where the Chat name has no number,
/// so a Chat zero still stands.
pub fn read_usage(usage: &Value) -> Usage {
    let number = |chat: &str, responses: &str| {
        let read = |path| usage.pointer(path).and_then(Value::as_u64);
        read(chat).or_else(|| read(responses)).unwrap_or(0)
    };
    let cached = number(
        "/prompt_tokens_details/cached_tokens",
        "/input_tokens_details/cached_tokens",
    );
    Usage {
        requests: 1,
        input_tokens: number("/prompt_tokens", "/input_tokens").saturating_sub(cached),
        cache_read_tokens: cached,
        output_tokens: number("/completion_tokens", "/output_tokens"),
        cache_write_tokens: 0,
    }
}

fn failure(chunk: &Value) -> Failure {
    let error = chunk.get("error").unwrap_or(chunk);
    let status = error
        .get("code")
        .and_then(Value::as_u64)
        .filter(|s| (400..600).contains(s))
        .unwrap_or(500) as u16;
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("the upstream answer failed");
    Failure {
        status,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chunk(delta: Value, finish: Option<&str>) -> Value {
        json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
    }

    #[test]
    fn refusals_are_said_as_text() {
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        for c in [
            chunk(
                json!({"role": "assistant", "content": null, "refusal": ""}),
                None,
            ),
            chunk(json!({"refusal": "I can't"}), None),
            chunk(json!({"refusal": " help."}), Some("stop")),
        ] {
            events.feed(&c, &mut out);
        }
        assert_eq!(
            out,
            [Event::Text("I can't".into()), Event::Text(" help.".into())]
        );
        // A whole message says it once.
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        let whole = json!({"choices": [{"message": {"role": "assistant", "content": null, "refusal": "No."}, "finish_reason": "stop"}]});
        events.feed(&whole, &mut out);
        assert_eq!(out, [Event::Text("No.".into())]);
    }

    /// Some servers stream a call to a tool without parameters with no
    /// argument text at all; Codex parses what it gets as JSON.
    #[test]
    fn a_call_without_arguments_reads_as_an_empty_object() {
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        for c in [
            chunk(
                json!({"tool_calls": [{"index": 0, "id": "call_a", "function": {"name": "list_mcp_resources"}}]}),
                None,
            ),
            chunk(
                json!({"tool_calls": [{"index": 1, "id": "call_b", "function": {"name": "list_mcp_resources", "arguments": ""}}]}),
                None,
            ),
            chunk(json!({}), Some("tool_calls")),
        ] {
            events.feed(&c, &mut out);
        }
        events.finish(&mut out);
        let inputs: Vec<&str> = out
            .iter()
            .filter_map(|e| match e {
                Event::Call(call) => Some(call.input.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(inputs, ["{}", "{}"]);
    }

    #[test]
    fn gathers_interleaved_tool_calls() {
        let mut events = Events::new(HashSet::from(["apply_patch".to_owned()]));
        let mut out = Vec::new();
        for c in [
            chunk(json!({"role": "assistant", "content": "On it."}), None),
            chunk(
                json!({"tool_calls": [{"index": 0, "id": "call_a", "function": {"name": "shell", "arguments": "{\"cmd\""}}]}),
                None,
            ),
            chunk(
                json!({"tool_calls": [{"index": 1, "id": "call_b", "function": {"name": "apply_patch", "arguments": "{\"input\":"}}]}),
                None,
            ),
            chunk(
                json!({"tool_calls": [{"index": 0, "function": {"arguments": ":\"ls\"}"}}]}),
                None,
            ),
            chunk(
                json!({"tool_calls": [{"index": 1, "function": {"arguments": "\"*** Begin\"}"}}]}),
                None,
            ),
            chunk(json!({}), Some("tool_calls")),
            json!({"object": "chat.completion.chunk", "choices": [], "usage": {"prompt_tokens": 50, "completion_tokens": 20, "prompt_tokens_details": {"cached_tokens": 40}}}),
        ] {
            events.feed(&c, &mut out);
        }
        events.finish(&mut out);
        assert_eq!(out[0], Event::Text("On it.".into()));
        assert_eq!(
            out[1],
            Event::Call(Call {
                id: "call_a".into(),
                name: "shell".into(),
                input: r#"{"cmd":"ls"}"#.into(),
                kind: ToolKind::Function
            })
        );
        assert_eq!(
            out[2],
            Event::Call(Call {
                id: "call_b".into(),
                name: "apply_patch".into(),
                input: "*** Begin".into(),
                kind: ToolKind::Freeform
            })
        );
        let Event::Done { stop, usage } = &out[3] else {
            panic!("expected the end, got {:?}", out[3]);
        };
        assert_eq!(*stop, Stop::ToolUse);
        assert_eq!((usage.input_tokens, usage.cache_read_tokens), (10, 40));
    }

    #[test]
    fn reasoning_and_whole_completions() {
        let completion = json!({"object": "chat.completion", "choices": [{"index": 0,
            "message": {"role": "assistant", "content": "42", "reasoning_content": "Think"},
            "finish_reason": "length"}], "usage": {"prompt_tokens": 3, "completion_tokens": 4}});
        let out = whole(&completion, HashSet::new());
        assert_eq!(out[0], Event::Reasoning("Think".into()));
        assert_eq!(out[1], Event::Text("42".into()));
        assert!(matches!(
            out[2],
            Event::Done {
                stop: Stop::Length,
                ..
            }
        ));
    }

    #[test]
    fn thinking_and_text_in_typed_parts() {
        // Mistral streams a thinking model's answer as content parts, the
        // thinking's own text in parts too, then falls back to strings.
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        for c in [
            chunk(json!({"role": "assistant", "content": ""}), None),
            chunk(
                json!({"content": [{"type": "thinking", "thinking": [{"type": "text", "text": "The"}], "closed": true}]}),
                None,
            ),
            chunk(
                json!({"content": [
                    {"type": "thinking", "thinking": [{"type": "text", "text": "erse."}], "closed": true},
                    {"type": "text", "text": "Got it, "}
                ]}),
                None,
            ),
            chunk(json!({"content": "all good."}), None),
            chunk(
                json!({"content": [{"type": "image_url", "image_url": {"url": "x"}}, {"type": "refusal", "refusal": "!"}]}),
                Some("stop"),
            ),
        ] {
            events.feed(&c, &mut out);
        }
        events.finish(&mut out);
        assert_eq!(
            out[..5],
            [
                Event::Reasoning("The".into()),
                Event::Reasoning("erse.".into()),
                Event::Text("Got it, ".into()),
                Event::Text("all good.".into()),
                Event::Text("!".into()),
            ]
        );
        assert!(matches!(
            out[5],
            Event::Done {
                stop: Stop::End,
                ..
            }
        ));

        let completion = json!({"object": "chat.completion", "choices": [{"index": 0,
            "message": {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "Short answer."},
                {"type": "text", "text": "Test received."}
            ]}, "finish_reason": "stop"}]});
        let out = whole(&completion, HashSet::new());
        assert_eq!(out[0], Event::Reasoning("Short answer.".into()));
        assert_eq!(out[1], Event::Text("Test received.".into()));
    }

    #[test]
    fn thinking_under_two_names_counts_once() {
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        events.feed(
            &chunk(
                json!({"reasoning_content": "Hmm", "reasoning": "Hmm",
                    "content": [{"type": "thinking", "thinking": "Hmm"}, {"type": "text", "text": "Yes"}]}),
                None,
            ),
            &mut out,
        );
        events.feed(
            &chunk(json!({"reasoning_details": [{"type": "reasoning.text", "text": " more"}, {"type": "reasoning.encrypted", "data": "x"}]}), None),
            &mut out,
        );
        assert_eq!(
            out,
            [
                Event::Reasoning("Hmm".into()),
                Event::Text("Yes".into()),
                Event::Reasoning(" more".into()),
            ]
        );
    }

    #[test]
    fn errors_and_cut_streams() {
        let mut events = Events::new(HashSet::new());
        let mut out = Vec::new();
        events.feed(
            &json!({"error": {"message": "overloaded", "code": 503}}),
            &mut out,
        );
        assert_eq!(
            out,
            [Event::Error(Failure {
                status: 503,
                message: "overloaded".into()
            })]
        );
        let mut cut = Events::new(HashSet::new());
        let mut out = Vec::new();
        cut.feed(&chunk(json!({"content": "Hi"}), None), &mut out);
        cut.finish(&mut out);
        assert!(matches!(out.last(), Some(Event::Error(f)) if f.status == 502));
    }
}
