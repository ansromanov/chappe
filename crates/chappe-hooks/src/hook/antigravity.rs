//! The hooks of the Antigravity CLI (`agy`): `chappe hook antigravity <Event>`.
//!
//! Antigravity runs a command on `SessionStart`, before each model call (`PreInvocation`) and
//! so on, with the event as JSON on standard input (`conversationId`, `cwd`, `transcriptPath`,
//! ...), and takes `{"injectSteps": [{"systemMessage": {"systemMessage": "..."}}]}` from standard
//! output as a message to the model. The hooks here map those onto the ones of Claude Code:
//! `SessionStart` registers, `PreInvocation` is the checkpoint that hands over the inbox. There is
//! no waiter: an idle Antigravity session is not woken (see docs/hooks.md). The format is from
//! the official documentation, https://antigravity.google/docs/hooks.md; not yet tried on a
//! machine with the tool installed.

use serde_json::{Value, json};

/// The event of Claude Code that the work of an Antigravity event is, or none when chappe has
/// nothing to do at it.
pub(super) fn checkpoint(event: &str) -> Option<&'static str> {
    match event {
        "SessionStart" => Some("SessionStart"),
        "PreInvocation" => Some("PreInvocation"),
        _ => None,
    }
}

/// The payload as the hooks of Claude Code have it, so that one code serves both.
pub(super) fn as_claude(payload: &Value) -> Value {
    let cwd = payload["cwd"]
        .as_str()
        .or_else(|| payload["workspacePaths"][0].as_str());
    json!({
        "session_id": payload["conversationId"],
        "transcript_path": payload["transcriptPath"],
        "cwd": cwd,
        "hook_event_name": payload["hookEventName"],
    })
}

/// What a hook prints to hand a text to the model.
pub(super) fn inject(text: &str) -> Value {
    json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_of_antigravity_is_read_like_one_of_claude_code() {
        let p = json!({"conversationId": "c-1", "transcriptPath": "/t.jsonl", "cwd": "/work",
                       "workspacePaths": ["/other"], "hookEventName": "SessionStart"});
        let c = as_claude(&p);
        assert_eq!(c["session_id"], "c-1");
        assert_eq!(c["cwd"], "/work");
        assert_eq!(c["transcript_path"], "/t.jsonl");
        // Without a cwd the first workspace is the working directory.
        let q = as_claude(&json!({"conversationId": "c-2", "workspacePaths": ["/ws"]}));
        assert_eq!(q["cwd"], "/ws");
    }

    #[test]
    fn only_the_start_and_the_call_to_the_model_are_checkpoints() {
        assert_eq!(checkpoint("SessionStart"), Some("SessionStart"));
        assert_eq!(checkpoint("PreInvocation"), Some("PreInvocation"));
        for e in [
            "Stop",
            "PostToolUse",
            "PreToolUse",
            "PostInvocation",
            "Wait",
        ] {
            assert_eq!(checkpoint(e), None, "{e}");
        }
    }

    #[test]
    fn the_text_goes_out_as_one_system_message() {
        assert_eq!(
            inject("hi"),
            json!({"injectSteps": [{"systemMessage": {"systemMessage": "hi"}}]})
        );
    }
}
