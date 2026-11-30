//! Whether a Claude Code CLI is in the middle of a turn, read from the end of
//! its session file.
use serde_json::Value;
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// How much of the file's end is read: a turn's last entries fit in it.
const TAIL: u64 = 1 << 20;

/// What a prompt entry starts with when it ends a turn without a reply: a
/// stopped turn, or a slash or `!` command that ran on its own.
const NO_REPLY: [&str; 6] = [
    "[Request interrupted",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<local-command-caveat>",
    "<bash-stdout>",
    "<bash-stderr>",
];

/// `Some(true)` while a turn runs, `Some(false)` once it ended, None when the
/// file can't be read or its end holds no prompt or reply.
// shortcut: reads Claude Code's undocumented session file; if its entries
// change shape this returns None and the session just shows as idle.
pub fn claude_turn_running(transcript: &Path) -> Option<bool> {
    let mut file = std::fs::File::open(transcript).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    turn_running(&String::from_utf8_lossy(&tail))
}

fn turn_running(tail: &str) -> Option<bool> {
    tail.lines()
        .rev()
        .filter(|line| {
            line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")
        })
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["isSidechain"] != true)
        .find_map(|entry| match entry["type"].as_str()? {
            // A tool call waits for its result; any other stop ends the turn.
            "assistant" => Some(matches!(
                entry["message"]["stop_reason"].as_str(),
                None | Some("tool_use")
            )),
            "user" if entry["isMeta"] == true || entry["isCompactSummary"] == true => None,
            "user" => Some(!ends_without_reply(&entry["message"]["content"])),
            _ => None,
        })
}

fn ends_without_reply(content: &Value) -> bool {
    let text = match content {
        Value::String(text) => text.as_str(),
        Value::Array(blocks) => blocks
            .iter()
            .find_map(|block| block["text"].as_str())
            .unwrap_or_default(),
        _ => "",
    };
    let lead = text.trim_start();
    NO_REPLY.iter().any(|tag| lead.starts_with(tag))
}

#[cfg(test)]
mod tests {
    use super::turn_running;

    const PROMPT: &str = r#"{"type":"user","message":{"role":"user","content":"build it"}}"#;
    const CALL: &str = r#"{"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"tool_use"}]}}"#;
    const RESULT: &str =
        r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#;
    const ANSWER: &str =
        r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text"}]}}"#;
    const STOPPED: &str = r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
    const LOCAL: &str = r#"{"type":"user","message":{"content":"<local-command-stdout>Compacted</local-command-stdout>"}}"#;
    const META: &str =
        r#"{"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x"}}"#;
    const OTHER: &str = r#"{"type":"last-prompt"}"#;
    const SIDE: &str =
        r#"{"type":"assistant","isSidechain":true,"message":{"stop_reason":"tool_use"}}"#;

    fn file(lines: &[&str]) -> String {
        lines.join("\n")
    }

    #[test]
    fn a_turn_runs_from_the_prompt_until_the_final_answer() {
        assert_eq!(turn_running(&file(&[ANSWER, PROMPT])), Some(true));
        assert_eq!(turn_running(&file(&[PROMPT, CALL])), Some(true));
        assert_eq!(
            turn_running(&file(&[PROMPT, CALL, RESULT, SIDE])),
            Some(true)
        );
        assert_eq!(
            turn_running(&file(&[PROMPT, CALL, RESULT, ANSWER, OTHER])),
            Some(false)
        );
    }

    #[test]
    fn a_stopped_turn_or_a_local_command_is_not_running() {
        assert_eq!(turn_running(&file(&[PROMPT, CALL, STOPPED])), Some(false));
        assert_eq!(turn_running(&file(&[ANSWER, META, LOCAL])), Some(false));
        assert_eq!(turn_running(&file(&[ANSWER, META])), Some(false));
    }

    #[test]
    fn nothing_readable_is_unknown() {
        assert_eq!(
            turn_running(&file(&[OTHER, "{\"type\":\"user\" cut"])),
            None
        );
    }
}
