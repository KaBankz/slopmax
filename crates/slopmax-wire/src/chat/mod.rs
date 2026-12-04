//! OpenAI Chat Completions.

pub mod events;
pub mod reply;
pub mod request;

use serde_json::{Value, json};

use super::Outcome;

/// Clients read `retry-after`; the code names the cause.
pub fn limit_reached(message: &str) -> Value {
    json!({ "error": {
        "type": "rate_limit_error",
        "code": "rate_limit_exceeded",
        "message": message,
    } })
}

/// A whole `chat.completion`, or the stream chunk that carries usage (the
/// last one, when the client asked for `stream_options.include_usage`).
pub fn observe(event: &Value, outcome: &mut Outcome) {
    let Some(usage) = event.get("usage").filter(|u| u.is_object()) else {
        return;
    };
    let read = events::read_usage(usage);
    let total = &mut outcome.usage;
    total.input_tokens = read.input_tokens;
    total.cache_read_tokens = read.cache_read_tokens;
    total.output_tokens = read.output_tokens;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_comes_from_the_final_chunk() {
        let mut outcome = Outcome::default();
        observe(
            &json!({"object": "chat.completion.chunk", "choices": [], "usage": null}),
            &mut outcome,
        );
        assert_eq!(outcome.usage.output_tokens, 0);
        observe(
            &json!({"object": "chat.completion.chunk", "choices": [], "usage": {
                "prompt_tokens": 120, "completion_tokens": 30,
                "prompt_tokens_details": {"cached_tokens": 100}
            }}),
            &mut outcome,
        );
        let usage = outcome.usage;
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_tokens,
                usage.output_tokens
            ),
            (20, 100, 30)
        );
    }

    #[test]
    fn usage_named_as_responses_names_it_counts() {
        let mut outcome = Outcome::default();
        observe(
            &json!({"object": "chat.completion", "usage": {
                "input_tokens": 120, "output_tokens": 30,
                "input_tokens_details": {"cached_tokens": 100}
            }}),
            &mut outcome,
        );
        let usage = &outcome.usage;
        let counts = (
            usage.input_tokens,
            usage.cache_read_tokens,
            usage.output_tokens,
        );
        assert_eq!(counts, (20, 100, 30));
        // The Chat name wins, a zero included.
        observe(
            &json!({"object": "chat.completion", "usage": {
                "prompt_tokens": 7, "completion_tokens": 0, "output_tokens": 30
            }}),
            &mut outcome,
        );
        let usage = &outcome.usage;
        let counts = (
            usage.input_tokens,
            usage.cache_read_tokens,
            usage.output_tokens,
        );
        assert_eq!(counts, (7, 0, 0));
    }
}
