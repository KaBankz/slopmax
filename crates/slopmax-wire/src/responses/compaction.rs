//! Codex's remote compaction, for models that cannot do it themselves.
//!
//! Codex asks for compaction by ending a request's input with a
//! `compaction_trigger` item and expects one `compaction` item back, whose
//! sealed content stands in for the history from then on. For a model
//! reached by translation, slopmax asks the model for a summary instead,
//! seals it in the item itself, and opens it again when the item comes
//! back.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::ir::{Failure, Stop};

/// Marks compaction content slopmax sealed.
const SEAL: &str = "slopmax1:";

/// What the model is asked to write when compacting.
pub const PROMPT: &str = "Summarize this conversation so that another assistant can \
    continue the task without it. Include the goal and the user's instructions, what has \
    been done (files read or changed, commands run, and what they showed), decisions \
    made, and what remains to do. Write only the summary.";

/// Introduces a summary when the history it replaced comes back.
pub const PREFIX: &str = "The conversation so far was compacted into this summary. \
    Continue the task from it:";

/// Seals a summary into compaction content.
pub fn seal(summary: &str) -> String {
    format!("{SEAL}{}", STANDARD.encode(summary))
}

/// The summary in compaction content slopmax sealed.
pub fn open(content: &str) -> Option<String> {
    let encoded = content.strip_prefix(SEAL)?;
    String::from_utf8(STANDARD.decode(encoded).ok()?).ok()
}

/// Why the model's answer to the summary prompt cannot stand in for the
/// history, if it cannot: Codex drops the history for whatever summary it
/// gets back, so an empty, cut-off or filtered one would lose the
/// conversation. Failing the compaction keeps it. `called` is whether the
/// model called a tool, which it was told not to.
pub fn unfit(summary: &str, stop: Stop, called: bool) -> Option<Failure> {
    let reason = match stop {
        Stop::Length => "the summary was cut off at the model's output limit",
        Stop::Filtered => "a content filter stopped the summary",
        Stop::ToolUse => "the model called a tool instead of writing a summary",
        _ if called => "the model called a tool instead of writing a summary",
        _ if summary.trim().is_empty() => "the model wrote no summary",
        Stop::End | Stop::Sequence => return None,
    };
    Some(Failure {
        status: 502,
        message: format!("slopmax could not compact the conversation: {reason}"),
    })
}

/// Whether a Responses request needs compaction done by slopmax on an API
/// that cannot do it: it asks for compaction, or brings back a summary
/// slopmax sealed.
pub fn involved(body: &[u8]) -> bool {
    // Most requests never mention compaction, and need no parse to tell.
    if memchr::memmem::find(body, b"compaction").is_none() {
        return false;
    }
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let items = body.get("input").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .any(|item| match item.get("type").and_then(Value::as_str) {
            Some("compaction_trigger") => true,
            Some("compaction") => item
                .get("encrypted_content")
                .and_then(Value::as_str)
                .is_some_and(|content| content.starts_with(SEAL)),
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_requests_that_need_local_compaction() {
        let trigger = br#"{"input":[{"type":"message","role":"user","content":"hi"},{"type":"compaction_trigger"}]}"#;
        assert!(involved(trigger));
        let ours = format!(
            r#"{{"input":[{{"type":"compaction","encrypted_content":"{}"}}]}}"#,
            seal("done")
        );
        assert!(involved(ours.as_bytes()));
        // OpenAI's own summary is for OpenAI; talk of compaction is talk.
        assert!(!involved(
            br#"{"input":[{"type":"compaction","encrypted_content":"gAAAA"}]}"#
        ));
        assert!(!involved(
            br#"{"input":[{"type":"message","role":"user","content":"what is compaction_trigger?"}]}"#
        ));
        assert!(!involved(br#"{"input":"compaction"}"#));
        assert!(!involved(br#"{"input":[]}"#));
    }

    #[test]
    fn only_a_finished_written_summary_replaces_the_history() {
        assert_eq!(unfit("Fixed a.rs.", Stop::End, false), None);
        assert_eq!(unfit("Fixed a.rs.", Stop::Sequence, false), None);
        for (summary, stop, called, why) in [
            ("", Stop::End, false, "wrote no summary"),
            (" \n", Stop::End, false, "wrote no summary"),
            ("Fixed a", Stop::Length, false, "cut off"),
            ("Fixed", Stop::Filtered, false, "content filter"),
            ("", Stop::ToolUse, false, "called a tool"),
            ("Let me look.", Stop::End, true, "called a tool"),
        ] {
            let failure = unfit(summary, stop, called).expect(why);
            assert_eq!(failure.status, 502);
            assert!(failure.message.contains(why), "{}", failure.message);
        }
    }

    #[test]
    fn seals_round_trip_and_ignore_openais() {
        let sealed = seal("Fixed the bug in a.rs; tests pass.");
        assert!(sealed.starts_with("slopmax1:"));
        assert_eq!(
            open(&sealed).as_deref(),
            Some("Fixed the bug in a.rs; tests pass.")
        );
        assert_eq!(open("gAAAAABencrypted"), None);
    }
}
