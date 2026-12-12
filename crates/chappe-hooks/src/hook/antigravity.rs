//! The hooks of the Antigravity CLI (`agy`): `chappe hook antigravity <Event>`.
//!
//! Antigravity runs a command on `SessionStart`, before each model call (`PreInvocation`) and
//! so on, with the event as JSON on standard input, and takes
//! `{"injectSteps": [{"systemMessage": {"systemMessage": "..."}}]}` from standard output as a
//! message to the model. The hooks here map those onto the ones of Claude Code: `SessionStart`
//! registers, `PreInvocation` is the checkpoint that hands over the inbox. There is no waiter:
//! an idle Antigravity session is not woken (see docs/antigravity.md).
//!
//! Checked on a real install (`agy` 1.5.2 and 1.5.30, December 2026): every event carries
//! `conversationId`, `workspacePaths`, `transcriptPath`, `artifactDirectoryPath`, `modelName`
//! and `lastUserInput`; 1.5.30 adds `cwd`, `hookEventName` and `rootConversationId`. A
//! conversation resumed with `agy --conversation <id>` gets no `SessionStart`, so its first
//! `PreInvocation` registers it.

use serde_json::{Value, json};

/// The event of Claude Code that the work of an Antigravity event is, or none when chappe has
/// nothing to do at it. `registered`: a handle is remembered for the conversation; a model call
/// of one without (a resumed conversation, or a start the service missed) registers it.
pub(super) fn checkpoint(event: &str, registered: bool) -> Option<&'static str> {
    match event {
        "SessionStart" => Some("SessionStart"),
        "PreInvocation" if registered => Some("PreInvocation"),
        "PreInvocation" => Some("SessionStart"),
        _ => None,
    }
}

/// Whether the hook runs inside a subagent: a conversation whose root is another one. Its
/// hooks neither register it nor take the inbox of the conversation that started it.
pub(super) fn is_subagent(payload: &Value) -> bool {
    match (
        payload["conversationId"].as_str(),
        payload["rootConversationId"].as_str(),
    ) {
        (Some(id), Some(root)) => !root.is_empty() && root != id,
        _ => false,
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
    fn the_payload_of_agy_1_5_2_has_no_cwd_and_its_first_workspace_stands_for_it() {
        // The fields `agy` 1.5.2 sent on a real install (values made up).
        let p = json!({"artifactDirectoryPath": "/a", "conversationId": "c-3",
                       "lastUserInput": "hi", "modelName": "m", "transcriptPath": "/t.jsonl",
                       "workspacePaths": ["/ws", "/ws2"]});
        let c = as_claude(&p);
        assert_eq!(c["session_id"], "c-3");
        assert_eq!(c["cwd"], "/ws");
    }

    #[test]
    fn only_the_start_and_the_call_to_the_model_are_checkpoints() {
        // (event, a handle is remembered for the conversation) -> the work
        let table = [
            ("SessionStart", false, Some("SessionStart")),
            ("SessionStart", true, Some("SessionStart")),
            ("PreInvocation", true, Some("PreInvocation")),
            // A resumed conversation (`agy --conversation`) gets no SessionStart.
            ("PreInvocation", false, Some("SessionStart")),
        ];
        for (event, known, want) in table {
            assert_eq!(checkpoint(event, known), want, "{event} {known}");
        }
        for e in [
            "Stop",
            "PostToolUse",
            "PreToolUse",
            "PostInvocation",
            "Wait",
        ] {
            assert_eq!(checkpoint(e, true), None, "{e}");
            assert_eq!(checkpoint(e, false), None, "{e}");
        }
    }

    #[test]
    fn a_subagent_is_a_conversation_whose_root_is_another() {
        let table = [
            (
                json!({"conversationId": "c", "rootConversationId": "c"}),
                false,
            ),
            (json!({"conversationId": "c"}), false),
            (
                json!({"conversationId": "s", "rootConversationId": "c"}),
                true,
            ),
            (
                json!({"conversationId": "s", "rootConversationId": ""}),
                false,
            ),
        ];
        for (p, want) in table {
            assert_eq!(is_subagent(&p), want, "{p}");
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
