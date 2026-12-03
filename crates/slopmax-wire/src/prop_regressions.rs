//! Every translation and stream-reading bug fixed so far, restated as the
//! general rule it broke and checked over generated inputs. Each property
//! names the commit that fixed the bug it guards.

use std::collections::HashSet;

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::ir::{Call, Event, Message, Part, Reasoning, Request, Role, ToolKind, ToolResult};
use crate::sse::{Coding, Shape, Tap};
use crate::{Dialect, Opening, Outcome, chat, messages, responses, translate};

/// Text worth carrying: never empty, any characters JSON can hold.
fn text() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 .,!?'\"\\\\\n\u{e9}\u{4e16}\u{1f600}]{1,24}"
}

/// `whole` cut into pieces at the given points, every piece kept.
fn pieces(whole: &str, cuts: &[usize]) -> Vec<String> {
    let bounds: Vec<usize> = whole.char_indices().map(|(at, _)| at).collect();
    let mut cuts: Vec<usize> = cuts
        .iter()
        .filter(|_| !bounds.is_empty())
        .map(|c| bounds[c % bounds.len()])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    let mut at = 0;
    for cut in cuts.into_iter().chain([whole.len()]) {
        if cut > at {
            out.push(whole[at..cut].to_owned());
        }
        at = cut;
    }
    out
}

fn chat_chunk(delta: Value, finish: Option<&str>) -> Value {
    json!({"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
}

fn texts(events: &[Event]) -> (String, String) {
    let mut text = String::new();
    let mut reasoning = String::new();
    for event in events {
        match event {
            Event::Text(t) => text.push_str(t),
            Event::Reasoning(t) => reasoning.push_str(t),
            _ => {}
        }
    }
    (text, reasoning)
}

proptest! {
    /// 3442bfe: a call to a tool without parameters may stream no argument
    /// text at all, or only whitespace; Codex parses the input as JSON and
    /// strict Chat APIs refuse `""`. Whatever arrives, a function call's
    /// input is JSON both ways.
    #[test]
    fn function_call_arguments_are_always_json(
        args in prop_oneof![
            Just(String::new()),
            "[ \t\n]{1,4}",
            Just("{}".to_owned()),
            ("[a-z]{1,6}", 0u32..1000).prop_map(|(k, v)| format!(r#"{{"{k}": {v}}}"#)),
        ],
        cuts in prop::collection::vec(any::<usize>(), 0..4),
        named_once in any::<bool>(),
    ) {
        let mut events = chat::events::Events::new(HashSet::new());
        let mut out = Vec::new();
        let mut first = json!({"tool_calls": [{"index": 0, "id": "call_a", "function": {"name": "list"}}]});
        if !named_once {
            first["tool_calls"][0]["function"]["arguments"] = json!("");
        }
        events.feed(&chat_chunk(first, None), &mut out);
        for piece in pieces(&args, &cuts) {
            let delta = json!({"tool_calls": [{"index": 0, "function": {"arguments": piece}}]});
            events.feed(&chat_chunk(delta, None), &mut out);
        }
        events.feed(&chat_chunk(json!({}), Some("tool_calls")), &mut out);
        events.finish(&mut out);
        let calls: Vec<&Call> = out.iter().filter_map(|e| match e {
            Event::Call(call) => Some(call),
            _ => None,
        }).collect();
        prop_assert_eq!(calls.len(), 1);
        prop_assert!(serde_json::from_str::<Value>(&calls[0].input).is_ok(), "{:?}", calls[0].input);

        // And back up: a replayed call with blank arguments goes out as JSON.
        let request = Request {
            model: "m".into(),
            messages: vec![
                Message { role: Role::User, parts: vec![Part::Text("go".into())] },
                Message { role: Role::Assistant, parts: vec![Part::Call(Call {
                    id: "c1".into(), name: "list".into(), input: args.clone(), kind: ToolKind::Function,
                })] },
            ],
            ..Request::default()
        };
        let body = chat::request::encode(&request);
        let sent = body["messages"][1]["tool_calls"][0]["function"]["arguments"].as_str().unwrap();
        prop_assert!(serde_json::from_str::<Value>(sent).is_ok(), "{:?}", sent);
    }

    /// 046b49e: a model that declines says why in a refusal, not in text;
    /// dropping it left Claude Code an empty answer. However a refusal
    /// arrives, streamed in pieces or whole, from Chat or Responses, its
    /// words reach the client as text.
    #[test]
    fn refusals_reach_the_client_as_text(said in text(), cuts in prop::collection::vec(any::<usize>(), 0..5)) {
        let parts = pieces(&said, &cuts);

        let mut events = chat::events::Events::new(HashSet::new());
        let mut out = Vec::new();
        events.feed(&chat_chunk(json!({"role": "assistant", "content": null, "refusal": ""}), None), &mut out);
        for part in &parts {
            events.feed(&chat_chunk(json!({"refusal": part}), None), &mut out);
        }
        events.feed(&chat_chunk(json!({}), Some("stop")), &mut out);
        events.finish(&mut out);
        prop_assert_eq!(&texts(&out).0, &said);

        let whole = json!({"choices": [{"message": {"role": "assistant", "content": null, "refusal": said}, "finish_reason": "stop"}]});
        prop_assert_eq!(&texts(&chat::events::whole(&whole, HashSet::new())).0, &said);

        let mut events = responses::events::Events::new();
        let mut out = Vec::new();
        for part in &parts {
            events.feed(&json!({"type": "response.refusal.delta", "item_id": "m1", "delta": part}), &mut out);
        }
        events.feed(&json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m1",
            "content": [{"type": "refusal", "refusal": said}]}}), &mut out);
        events.feed(&json!({"type": "response.completed", "response": {}}), &mut out);
        prop_assert_eq!(&texts(&out).0, &said);

        let response = json!({"output": [{"type": "message", "id": "m1", "content": [{"type": "refusal", "refusal": said}]}]});
        prop_assert_eq!(&texts(&responses::events::whole(&response)).0, &said);
    }

    /// 562a7df: thinking sent under several names at once was passed on
    /// once per name, and content sent as typed parts (Mistral's thinking
    /// models) was dropped whole. Each piece of thinking and of text is
    /// said exactly once, whichever names and shapes carry it.
    #[test]
    fn thinking_and_text_are_said_once_whatever_their_shape(
        chunks in prop::collection::vec((text(), text(), 0u8..4, prop::sample::subsequence(
            vec!["reasoning_content", "reasoning", "reasoning_details"], 1..=3)), 1..5),
    ) {
        let mut events = chat::events::Events::new(HashSet::new());
        let mut out = Vec::new();
        let (mut thought, mut said) = (String::new(), String::new());
        for (thinking, answer, shape, names) in &chunks {
            thought.push_str(thinking);
            said.push_str(answer);
            let delta = match shape {
                // The thinking under one or more names at once, the text a string.
                0 => {
                    let mut delta = json!({"content": answer});
                    for name in names {
                        delta[*name] = json!(thinking);
                    }
                    delta
                }
                // Typed parts: thinking whose text is a list of parts, then text.
                1 => json!({"content": [
                    {"type": "thinking", "thinking": [{"type": "text", "text": thinking}], "closed": true},
                    {"type": "text", "text": answer}]}),
                // Typed parts, and the thinking under a name besides.
                2 => json!({"reasoning_content": thinking, "content": [
                    {"type": "thinking", "thinking": thinking}, {"type": "text", "text": answer}]}),
                // Plain strings among typed parts.
                _ => json!({"content": [{"type": "reasoning", "text": thinking}, answer]}),
            };
            events.feed(&chat_chunk(delta, None), &mut out);
        }
        events.feed(&chat_chunk(json!({}), Some("stop")), &mut out);
        events.finish(&mut out);
        let (text, reasoning) = texts(&out);
        prop_assert_eq!(text, said);
        prop_assert_eq!(reasoning, thought);
    }

    /// 4b707dc: a GPT model can answer in two messages, commentary and then
    /// the final answer, which ran together in the client. Messages a call
    /// doesn't divide are set apart by a paragraph break, whether they
    /// streamed or came whole; text never runs into another message's.
    #[test]
    fn separate_messages_never_run_together(
        items in prop::collection::vec(prop_oneof![
            (text(), prop::collection::vec(any::<usize>(), 0..3), any::<bool>(), any::<bool>())
                .prop_map(|(t, cuts, streamed, refusal)| Some((t, cuts, streamed, refusal))),
            Just(None),
        ], 1..6),
    ) {
        let mut events = responses::events::Events::new();
        let mut out = Vec::new();
        let mut expected = String::new();
        let mut in_segment = false;
        for (n, item) in items.iter().enumerate() {
            let id = format!("m{n}");
            match item {
                Some((said, cuts, streamed, refusal)) => {
                    if in_segment {
                        expected.push_str("\n\n");
                    }
                    expected.push_str(said);
                    in_segment = true;
                    let kind = if *refusal { "refusal" } else { "output_text" };
                    if *streamed {
                        let delta = if *refusal { "response.refusal.delta" } else { "response.output_text.delta" };
                        for piece in pieces(said, cuts) {
                            events.feed(&json!({"type": delta, "item_id": id, "delta": piece}), &mut out);
                        }
                    }
                    let part = if *refusal { json!({"type": kind, "refusal": said}) } else { json!({"type": kind, "text": said}) };
                    events.feed(&json!({"type": "response.output_item.done",
                        "item": {"type": "message", "id": id, "content": [part]}}), &mut out);
                }
                None => {
                    in_segment = false;
                    events.feed(&json!({"type": "response.output_item.done", "item": {
                        "type": "function_call", "call_id": format!("c{n}"), "name": "Bash", "arguments": "{}"}}), &mut out);
                }
            }
        }
        events.feed(&json!({"type": "response.completed", "response": {}}), &mut out);
        prop_assert_eq!(texts(&out).0, expected);
    }

    /// 4b707dc: Claude Code adds tools mid-conversation in `tool_addition`
    /// blocks; a GPT model was told of them but could not call them. Every
    /// tool defined anywhere in the conversation reaches the upstream, once.
    #[test]
    fn tools_added_mid_conversation_are_offered_once(
        upfront in prop::collection::btree_set("[A-Z][a-z]{2,6}", 0..3),
        added in prop::collection::vec(("[A-Z][a-z]{2,6}", any::<bool>()), 1..5),
    ) {
        let tool = |name: &str| json!({"name": name, "input_schema": {"type": "object"}});
        let mut content = vec![json!({"type": "text", "text": "reminder"})];
        for (name, as_reference) in &added {
            content.push(if *as_reference {
                json!({"type": "tool_addition", "tool": {"type": "tool_reference", "name": name}})
            } else {
                json!({"type": "tool_addition", "tool": {"type": "tool_definition", "definition": tool(name)}})
            });
        }
        let body = json!({"model": "gpt-6-sol", "messages": [
            {"role": "user", "content": "go"},
            {"role": "system", "content": content},
        ], "tools": upfront.iter().map(|n| tool(n)).collect::<Vec<_>>()});
        let request = messages::request::decode(&body).unwrap();
        let names: Vec<&str> = request.tools.iter().map(|t| t.name.as_str()).collect();
        let unique: HashSet<&str> = names.iter().copied().collect();
        prop_assert_eq!(unique.len(), names.len(), "{:?}", names);
        let defined = upfront.iter().map(String::as_str)
            .chain(added.iter().filter(|(_, r)| !r).map(|(n, _)| n.as_str()));
        for name in defined {
            prop_assert!(unique.contains(name), "{} missing from {:?}", name, names);
        }
        for dialect in [Dialect::Responses, Dialect::Chat] {
            let sent = translate::encode(dialect, &request);
            prop_assert_eq!(sent["tools"].as_array().map_or(0, Vec::len), names.len());
        }
    }

    /// f7852c4: Claude Code's Read tool hands a PDF back as a document
    /// inside its tool result, and only the line of text beside it reached
    /// a GPT model. Every image and document a tool returned reaches the
    /// model in either upstream format.
    #[test]
    fn media_a_tool_returned_reaches_the_model(
        parts in prop::collection::vec((0u8..3, "[A-Za-z0-9+/]{4,16}"), 1..6),
    ) {
        let mut content = Vec::new();
        let mut media = Vec::new();
        for (kind, data) in &parts {
            match kind {
                0 => content.push(json!({"type": "text", "text": format!("read {data}")})),
                1 => {
                    content.push(json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}}));
                    media.push(format!("data:image/png;base64,{data}"));
                }
                _ => {
                    content.push(json!({"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": data}}));
                    media.push(format!("data:application/pdf;base64,{data}"));
                }
            }
        }
        let body = json!({"model": "gpt-6-sol", "max_tokens": 1000, "messages": [
            {"role": "user", "content": "read it"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": content}]},
        ], "tools": [{"name": "Read", "input_schema": {"type": "object"}}]});
        let request = translate::decode(Dialect::Messages, body.to_string().as_bytes()).unwrap();
        for dialect in [Dialect::Responses, Dialect::Chat] {
            let sent = translate::encode(dialect, &request).to_string();
            for url in &media {
                prop_assert!(sent.contains(url.as_str()), "{:?}: {} missing from {}", dialect, url, sent);
            }
        }
    }

    /// f7852c4: a plain-text document lost its title and context, which is
    /// where Claude Code names the project doc it read. Whatever they say,
    /// both reach the model ahead of the document's text.
    #[test]
    fn text_documents_keep_their_title_and_context(
        title in "[ ]?[A-Za-z./]{1,12}[ ]?", context in "[A-Za-z ]{0,20}", data in text(),
    ) {
        let body = json!({"model": "m", "messages": [{"role": "user", "content": [
            {"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": data},
                "title": title, "context": context}]}]});
        let request = messages::request::decode(&body).unwrap();
        let Part::Text(said) = &request.messages[0].parts[0] else {
            return Err(TestCaseError::fail("a text document reads as text"));
        };
        prop_assert!(said.ends_with(&data));
        prop_assert!(said.contains(title.trim()));
        prop_assert!(said.contains(context.trim()));
    }

    /// 9e08549: thinking models behind Chat endpoints (DeepSeek's) refuse
    /// the second tool turn unless each turn that called a tool brings back
    /// what the model thought. Once any turn thought, every assistant turn
    /// with tool calls carries `reasoning_content`.
    #[test]
    fn thinking_tool_turns_carry_their_reasoning(
        turns in prop::collection::vec((any::<bool>(), any::<bool>(), prop::option::of(text())), 1..6),
    ) {
        let mut messages = Vec::new();
        for (n, (calls, says, thought)) in turns.iter().enumerate() {
            let mut parts = Vec::new();
            if let Some(thought) = thought {
                parts.push(Part::Reasoning(Reasoning { text: thought.clone(), opaque: None }));
            }
            if *says {
                parts.push(Part::Text("ok".into()));
            }
            if *calls {
                parts.push(Part::Call(Call { id: format!("c{n}"), name: "Bash".into(), input: "{}".into(), kind: ToolKind::Function }));
            }
            messages.push(Message { role: Role::User, parts: vec![Part::Text("go".into())] });
            messages.push(Message { role: Role::Assistant, parts });
            if *calls {
                messages.push(Message { role: Role::User, parts: vec![Part::Result(ToolResult {
                    id: format!("c{n}"), content: vec![Part::Text("done".into())], is_error: false })] });
            }
        }
        let thinks = turns.iter().any(|(_, _, t)| t.is_some());
        let request = Request { model: "deepseek-reasoner".into(), messages, ..Request::default() };
        let body = chat::request::encode(&request);
        for message in body["messages"].as_array().unwrap() {
            if message["role"] == "assistant" && message.get("tool_calls").is_some() && thinks {
                let reasoning = message.get("reasoning_content").and_then(Value::as_str);
                prop_assert!(reasoning.is_some_and(|r| !r.is_empty()), "{}", message);
            }
        }
    }

    /// 9e08549: a local compaction asks the model for a prose summary; a
    /// schema the client set for its answers (`codex exec --output-schema`)
    /// shaped the summary instead. A compaction request never carries one.
    #[test]
    fn compaction_requests_carry_no_answer_schema(compact in any::<bool>(), strict in any::<bool>()) {
        let request = Request {
            model: "m".into(),
            messages: vec![Message { role: Role::User, parts: vec![Part::Text("hi".into())] }],
            format: Some(crate::ir::Format { name: "out".into(), schema: json!({"type": "object"}), strict }),
            compact,
            ..Request::default()
        };
        let responses = translate::encode(Dialect::Responses, &request);
        let chat = translate::encode(Dialect::Chat, &request);
        prop_assert_eq!(responses.pointer("/text/format").is_some(), !compact);
        prop_assert_eq!(chat.get("response_format").is_some(), !compact);
    }

    /// 54a8252: OpenAI refuses a key out of credit with
    /// `{"type":"insufficient_quota","code":"credit_balance_exhausted"}`;
    /// slopmax read the code before the type, did not know that code, and
    /// passed the refusal to the agent instead of failing over. A failure
    /// whose code or type names a spent quota is the account's, wherever
    /// the event carries it, and every reader agrees.
    #[test]
    fn a_spent_quota_is_read_from_the_code_or_the_type(
        code in prop::option::of(prop::sample::select(CODES.to_vec())),
        kind in prop::option::of(prop::sample::select(CODES.to_vec())),
        nested in any::<bool>(),
    ) {
        let mut error = json!({"message": "no"});
        if let Some(code) = code { error["code"] = json!(code); }
        if let Some(kind) = kind { error["type"] = json!(kind); }
        let event = if nested {
            json!({"type": "response.failed", "response": {"error": error}})
        } else {
            json!({"type": "error", "error": error})
        };
        let named: Vec<&str> = [code, kind].into_iter().flatten().collect();
        let spent = named.iter().any(|c| SPENT.contains(c));
        let throttled = named.iter().any(|c| THROTTLED.contains(c));
        let expected = if spent {
            Opening::Refused { exhausted: true }
        } else if throttled {
            Opening::Refused { exhausted: false }
        } else {
            Opening::Content
        };
        prop_assert_eq!(Dialect::Responses.opening(&event), expected);
        let mut by_value = Outcome::default();
        Dialect::Responses.observe(&event, &mut by_value);
        prop_assert_eq!(by_value.exhausted, spent);
        let mut typed = Outcome::default();
        prop_assert!(responses::observe_raw(event.to_string().as_bytes(), &mut typed));
        prop_assert_eq!(typed.exhausted, spent);
    }

    /// dcc8387, 54ed9cb: token usage went uncounted for answers read whole
    /// (non-streaming) and then for answers Anthropic gzipped. The tap
    /// counts the same tokens however the answer is shaped, encoded, and
    /// cut into chunks.
    #[test]
    fn usage_counts_the_same_in_every_body_shape(
        (input, output, cached) in (0u64..100_000, 1u64..100_000, 0u64..1000),
        claude in any::<bool>(),
        coding in prop::option::of(prop::sample::select(vec![Coding::Gzip, Coding::Deflate])),
        cuts in prop::collection::vec(any::<usize>(), 0..6),
    ) {
        use std::io::Write;
        let (dialect, stream, whole, expected) = if claude {
            (
                Dialect::Messages,
                format!(concat!(
                    "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"usage\":{{\"input_tokens\":{},\"cache_read_input_tokens\":{},\"output_tokens\":1}}}}}}\n\n",
                    "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"delta\":{{\"text\":\"hi\"}}}}\n\n",
                    "event: message_delta\ndata: {{\"type\":\"message_delta\",\"usage\":{{\"output_tokens\":{}}}}}\n\n"),
                    input, cached, output),
                format!("{{\"type\":\"message\",\"usage\":{{\"input_tokens\":{input},\"cache_read_input_tokens\":{cached},\"output_tokens\":{output}}}}}"),
                (input, output, cached),
            )
        } else {
            let total = input + cached;
            (
                Dialect::Responses,
                format!(concat!(
                    "data: {{\"type\":\"response.created\"}}\n\n",
                    "data: {{\"type\":\"response.completed\",\"response\":{{\"usage\":{{\"input_tokens\":{},\"input_tokens_details\":{{\"cached_tokens\":{}}},\"output_tokens\":{}}}}}}}\n\n"),
                    total, cached, output),
                format!("{{\"object\":\"response\",\"usage\":{{\"input_tokens\":{total},\"input_tokens_details\":{{\"cached_tokens\":{cached}}},\"output_tokens\":{output}}}}}"),
                (input, output, cached),
            )
        };
        for (body, json) in [(stream, false), (whole, true)] {
            let bytes = match coding {
                None => body.into_bytes(),
                Some(Coding::Gzip) => {
                    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                    e.write_all(body.as_bytes()).unwrap();
                    e.finish().unwrap()
                }
                Some(Coding::Deflate) => {
                    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
                    e.write_all(body.as_bytes()).unwrap();
                    e.finish().unwrap()
                }
            };
            let shape = match (coding, json) {
                (Some(coding), json) => Shape::Compressed { coding, json },
                (None, true) => Shape::Json,
                (None, false) => Shape::Events,
            };
            let mut tap = Tap::new(dialect, shape);
            let mut at = 0;
            let mut cuts: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
            cuts.sort_unstable();
            for cut in cuts.into_iter().chain([bytes.len()]) {
                tap.feed(&bytes[at..cut]);
                at = cut;
            }
            let usage = tap.finish().usage;
            prop_assert_eq!(
                (usage.input_tokens, usage.output_tokens, usage.cache_read_tokens),
                expected,
                "{:?} {:?} json={}", dialect, coding, json
            );
        }
    }

    /// 1a957ae: Chat streams skip chunks whose usage is null by searching
    /// their bytes for the key; a key spelled with `\u` escapes must still
    /// be read. The usage chunk counts however its key is spelled.
    #[test]
    fn chat_usage_counts_however_its_key_is_spelled(
        prompt in 0u64..100_000, completion in 0u64..100_000,
        escaped in prop::collection::vec(any::<bool>(), 5),
    ) {
        let key: String = "usage".chars().zip(&escaped)
            .map(|(c, e)| if *e { format!("\\u{:04x}", c as u32) } else { c.to_string() })
            .collect();
        let stream = format!(concat!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"hi\"}}}}],\"usage\":null}}\n\n",
            "data: {{\"choices\":[],\"{}\":{{\"prompt_tokens\":{},\"completion_tokens\":{}}}}}\n\n",
            "data: [DONE]\n\n"), key, prompt, completion);
        let mut tap = Tap::new(Dialect::Chat, Shape::Events);
        tap.feed(stream.as_bytes());
        let usage = tap.finish().usage;
        prop_assert_eq!((usage.input_tokens, usage.output_tokens), (prompt, completion));
    }

    /// 57b512a: Grok Build zstd-compresses every model turn once xAI says
    /// it may, and slopmax read only plain JSON, so turns went unrecorded.
    /// A compressed request body reads back as exactly what was sent, and
    /// one that would come to more than the limit is refused.
    #[test]
    fn compressed_request_bodies_read_back_as_sent(
        body in prop::collection::vec(any::<u8>(), 0..2048),
        zstd in any::<bool>(),
        limit in 0usize..3000,
    ) {
        use std::io::Write;
        let (encoding, bytes): (&[u8], Vec<u8>) = if zstd {
            (b"zstd", ruzstd::encoding::compress_to_vec(&body[..], ruzstd::encoding::CompressionLevel::Fastest))
        } else {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&body).unwrap();
            (b"gzip", e.finish().unwrap())
        };
        let read = crate::sse::decompress(encoding, &bytes, limit);
        if body.len() <= limit {
            prop_assert_eq!(read, Some(body));
        } else {
            prop_assert_eq!(read, None);
        }
    }

    /// 82bd292: Claude Code gives its advisor tool a model of its own; when
    /// routing renamed the request's model, the advisor kept the old name,
    /// Claude refused the request, and Claude Code turned the advisor off.
    /// Every advisor that named the old model names the new one; nothing
    /// else in the body changes.
    #[test]
    fn advisors_follow_the_routed_model(
        tools in prop::collection::vec((any::<bool>(), prop::sample::select(vec!["from-model", "other-model"])), 0..5),
        to in "[a-z0-9-]{1,12}",
    ) {
        let body = json!({"model": "from-model", "messages": [], "tools": tools.iter().enumerate().map(|(n, (advisor, model))| {
            if *advisor {
                json!({"type": format!("advisor_2026010{n}"), "name": "advisor", "model": model})
            } else {
                json!({"name": format!("Tool{n}"), "input_schema": {"type": "object"}, "model": model})
            }
        }).collect::<Vec<_>>()});
        let bytes = body.to_string().into_bytes();
        let renamed = messages::rename_advisor(&bytes, "from-model", &to);
        let mut expected = body.clone();
        let mut changed = false;
        for tool in expected["tools"].as_array_mut().unwrap() {
            let advisor = tool["type"].as_str().is_some_and(|t| t.starts_with("advisor_"));
            if advisor && tool["model"] == "from-model" {
                tool["model"] = json!(to);
                changed = true;
            }
        }
        match renamed {
            Some(out) => {
                prop_assert!(changed);
                prop_assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), expected);
            }
            None => prop_assert!(!changed),
        }
    }

    /// b318e45: Claude seals an advisor's result to the account that made
    /// the call and refuses it from any other. A conversation moved to
    /// another account leaves exactly the calls it may not keep, with their
    /// results, and no assistant turn is left saying nothing.
    #[test]
    fn advisor_results_stay_with_the_account_that_made_them(
        turns in prop::collection::vec(prop::collection::vec((0u8..4, 0u8..4), 0..4), 1..4),
        keep in prop::collection::btree_set(0u8..4, 0..4),
    ) {
        let mut messages = Vec::new();
        for (t, blocks) in turns.iter().enumerate() {
            messages.push(json!({"role": "user", "content": format!("q{t}")}));
            let content: Vec<Value> = blocks.iter().map(|(kind, id)| {
                let id = format!("srvtoolu_{id}");
                match kind {
                    0 => json!({"type": "server_tool_use", "id": id, "name": "advisor", "input": {}}),
                    1 => json!({"type": "advisor_tool_result", "tool_use_id": id, "content": {"type": "advisor_result", "text": "x"}}),
                    2 => json!({"type": "text", "text": format!("said {t}")}),
                    _ => json!({"type": "thinking", "thinking": "hm", "signature": "s"}),
                }
            }).collect();
            messages.push(json!({"role": "assistant", "content": content}));
        }
        let body = json!({"model": "claude", "messages": messages});
        let bytes = body.to_string().into_bytes();
        let kept_id = |id: &str| keep.iter().any(|k| id == format!("srvtoolu_{k}"));
        let out = messages::strip_advisor(&bytes, kept_id);
        let advisor_id = |block: &Value| -> Option<String> {
            match block["type"].as_str()? {
                "server_tool_use" if block["name"] == "advisor" => block["id"].as_str().map(str::to_owned),
                "advisor_tool_result" => block["tool_use_id"].as_str().map(str::to_owned),
                _ => None,
            }
        };
        let dropped_any = body["messages"].as_array().unwrap().iter()
            .filter_map(|m| m["content"].as_array()).flatten()
            .filter_map(advisor_id).any(|id| !kept_id(&id));
        let Some(out) = out else {
            prop_assert!(!dropped_any);
            return Ok(());
        };
        let out: Value = serde_json::from_slice(&out).unwrap();
        let before = body["messages"].as_array().unwrap();
        let after = out["messages"].as_array().unwrap();
        prop_assert_eq!(before.len(), after.len());
        for (b, a) in before.iter().zip(after) {
            let Some(blocks) = b["content"].as_array() else {
                prop_assert_eq!(b, a);
                continue;
            };
            let wanted: Vec<Value> = blocks.iter().filter(|x| advisor_id(x).is_none_or(|id| kept_id(&id))).cloned().collect();
            let got = a["content"].as_array().unwrap();
            if wanted.len() == blocks.len() {
                prop_assert_eq!(b, a);
                continue;
            }
            // What stays stays in order; a turn left saying nothing gets a
            // stand-in, as Claude refuses an empty one.
            prop_assert_eq!(&got[..wanted.len()], &wanted[..]);
            prop_assert!(got.iter().any(|x| x["type"] == "text" && x["text"].as_str().is_some_and(|t| !t.trim().is_empty())
                || x["type"] != "text" && x["type"] != "thinking"), "{}", a);
        }
    }
}

/// Codes and types a failure event may carry: the account's (spent or
/// throttled) and the request's.
const CODES: [&str; 12] = [
    "usage_limit_reached",
    "usage_not_included",
    "insufficient_quota",
    "credit_balance_exhausted",
    "turn_rate_limit_exceeded",
    "server_is_overloaded",
    "rate_limit_exceeded",
    "billing_error",
    "invalid_request_error",
    "context_length_exceeded",
    "server_error",
    "",
];

/// The failure codes and types ChatGPT and OpenAI give for a spent quota or
/// credit balance, and for throttling: what the properties hold the
/// readers to, written out rather than taken from the code under test.
const SPENT: [&str; 5] = [
    "usage_limit_reached",
    "usage_limit_exceeded",
    "usage_not_included",
    "insufficient_quota",
    "credit_balance_exhausted",
];
const THROTTLED: [&str; 4] = [
    "turn_rate_limit_exceeded",
    "server_is_overloaded",
    "slow_down",
    "rate_limit_exceeded",
];
