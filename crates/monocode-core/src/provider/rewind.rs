//! Explicit provider rollback. This never starts a prompt or edits local history.
//! The methods and message shapes mirror the checked-in Codex and Pi adapters.
use super::*;

#[derive(Debug)]
pub struct RewindError {
    pub message: String,
    /// A destructive request may have reached the provider without its reply.
    pub provider_may_have_changed: bool,
}
impl From<String> for RewindError {
    fn from(message: String) -> Self {
        Self {
            message,
            provider_may_have_changed: false,
        }
    }
}
impl From<&str> for RewindError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl std::fmt::Display for RewindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RewindError {}
fn transport_error(message: String, mutating: bool) -> RewindError {
    RewindError {
        message,
        provider_may_have_changed: mutating,
    }
}

pub fn supports_rewind(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Codex | Kind::Pi | Kind::Omp | Kind::OpenCode | Kind::Claude
    )
}

/// Whether a cut can go to a copy and leave the original conversation alone.
/// Codex reverts its thread in place, and the installed app-server's
/// `thread/fork` is unverified, so Codex only rewinds.
pub fn supports_fork(kind: Kind) -> bool {
    supports_rewind(kind) && kind != Kind::Codex
}

/// Whether a cut at row `at` can offer to restore files: the provider keeps
/// file checkpoints, and the agent edited files from that message on.
pub fn restores_files(kind: Kind, rows: &[crate::session::transcript::Row], at: usize) -> bool {
    use crate::session::tool::ToolCall;
    // Shell commands count as no edit: no provider can restore what they did.
    let edits = |tool: ToolCall| {
        matches!(tool.summary().0.as_str(), "Edit" | "Write")
            // Edits the tool presentation leaves under their own name.
            || matches!(
                tool.name.to_lowercase().as_str(),
                "multiedit" | "notebookedit" | "patch" | "apply_patch"
            )
    };
    matches!(kind, Kind::Claude | Kind::OpenCode)
        && rows
            .get(at..)
            .into_iter()
            .flatten()
            .filter(|row| row.role == "tool")
            .any(|row| serde_json::from_str(&row.text).is_ok_and(edits))
}

const CLAUDE_AT: &str = "?at=";

/// Splits a Claude binding into its session and the entry a pending rewind
/// resumes at: `s?at=e` -> `("s", Some("e"))`. Bindings saved with an older
/// `&drops=` suffix keep working; the suffix is ignored.
pub fn claude_resume(binding: &str) -> (&str, Option<&str>) {
    match binding.split_once(CLAUDE_AT) {
        Some((session, rest)) => (session, rest.split('&').next()),
        None => (binding, None),
    }
}

/// A pending rewind forks the session at its entry, leaving the original
/// untouched. The fork's own id then replaces the binding.
// `--resume-drops-turn` is not used: it refuses a resume that drops more than
// one turn, and a cut can drop many.
pub(super) fn claude_resume_args(command: &mut Command, binding: &str) {
    let (session, at) = claude_resume(binding);
    command.args(["--resume", session]);
    if let Some(at) = at {
        command.args(["--resume-session-at", at, "--fork-session"]);
    }
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A prompt as both sides can compare it: whitespace squashed, `@path`
/// mentions cut to their file name (the composer sends `@src/a.rs` for the
/// `@a.rs` it shows) and a slash command Claude saved as tags read back as
/// `/name args`.
fn comparable(text: &str) -> String {
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let start = text.find(&open)? + open.len();
        let end = text[start..].find(&format!("</{name}>"))?;
        Some(text[start..start + end].trim().to_owned())
    };
    let text = match tag("command-name") {
        Some(name) => format!(
            "/{} {}",
            name.trim_start_matches('/'),
            tag("command-args").unwrap_or_default()
        ),
        None => text.to_owned(),
    };
    text.split_whitespace()
        .map(|word| match word.strip_prefix('@') {
            Some(path) => format!("@{}", path.rsplit('/').next().unwrap_or(path)),
            None => word.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether Claude's copy of a prompt is the message being cut. Claude may
/// prepend context (MCP hints), so containment is enough.
fn same_prompt(saved: &str, expected: &str) -> bool {
    let expected = comparable(expected);
    !expected.is_empty() && comparable(saved).contains(&expected)
}

/// User entries Claude writes itself: task notifications, reminders and the
/// output of commands run inside the CLI. They are not prompts the app sent.
const INJECTED: [&str; 9] = [
    "<task-notification>",
    "<system-reminder>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<local-command-caveat>",
    "<bash-input>",
    "<bash-stdout>",
    "<bash-stderr>",
    "<user-prompt-submit-hook>",
];

/// The text of a prompt the user sent, as opposed to tool results, injected
/// context, compaction summaries and the marker a stopped turn leaves behind.
pub(super) fn claude_prompt_text(entry: &Value) -> Option<String> {
    if entry["type"] != "user"
        || entry["isMeta"] == true
        || entry["isCompactSummary"] == true
        || entry.get("toolUseResult").is_some()
    {
        return None;
    }
    let text = match &entry["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) if !blocks.iter().any(|block| block["type"] == "tool_result") => {
            blocks
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => return None,
    };
    let lead = text.trim_start();
    (!lead.starts_with("[Request interrupted") && !INJECTED.iter().any(|tag| lead.starts_with(tag)))
        .then_some(text)
}

/// Where Claude keeps a session. It saves one only once it holds a message.
pub fn claude_transcript(
    account: &crate::session::profile::Profile,
    session: &str,
) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    std::fs::read_dir(account.home(Kind::Claude).ok()?.join("projects"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&name))
        .find(|path| path.is_file())
}

/// The record a running Claude CLI keeps for its process.
// shortcut: reads Claude Code's own undocumented `sessions/<pid>.json`; if a
// release drops that file this returns None and callers keep what they have.
fn claude_live_record(account: &crate::session::profile::Profile, pid: u32) -> Option<Value> {
    let record = account
        .home(Kind::Claude)
        .ok()?
        .join("sessions")
        .join(format!("{pid}.json"));
    let record: Value = serde_json::from_str(&std::fs::read_to_string(record).ok()?).ok()?;
    (record["pid"] == pid).then_some(record)
}

/// The session a running Claude CLI is on now. `/clear` and `/resume` typed
/// inside it move it away from the id it was started with.
pub fn claude_live_session(account: &crate::session::profile::Profile, pid: u32) -> Option<String> {
    claude_live_record(account, pid)?["sessionId"]
        .as_str()
        // The id becomes a CLI argument: accept only what a session id looks like.
        .filter(|id| id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .map(str::to_owned)
}

/// Whether a running Claude CLI says it is working on a turn (`busy`), as
/// opposed to `idle` or `waiting` on a permission prompt or question. None
/// when its record holds no status.
pub fn claude_live_busy(account: &crate::session::profile::Profile, pid: u32) -> Option<bool> {
    Some(claude_live_record(account, pid)?["status"].as_str()? == "busy")
}

/// The first message the user sent in a Claude session, to name it. Slash
/// commands and their output are stored as tagged text and are skipped.
pub fn claude_first_prompt(
    account: &crate::session::profile::Profile,
    session: &str,
) -> Option<String> {
    // Read line by line: the transcript can be hundreds of MB and the first
    // prompt sits near its start.
    let file = std::fs::File::open(claude_transcript(account, session)?).ok()?;
    std::io::BufRead::lines(std::io::BufReader::new(file))
        .map_while(Result::ok)
        .filter(|line| line.contains("\"uuid\""))
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .filter(|entry| entry["isSidechain"] != true)
        .filter_map(|entry| claude_prompt_text(&entry))
        .find(|text| !text.trim().is_empty() && !text.trim_start().starts_with('<'))
}

/// How far from its counted place a prompt may sit: a send that never reached
/// Claude, or an entry it wrote itself, shifts the count by one or two.
const DRIFT: usize = 3;

/// Finds the prompt `later` prompts before the end of the active chain, which
/// ends at `from` or else at the transcript's last entry. Returns the entry
/// before that prompt (None when nothing precedes it) and the prompt's own id.
/// `expected` is the message being cut at. The prompt at the counted place
/// wins when its text matches; otherwise the nearest one within `DRIFT` whose
/// text matches. A message without text only takes the counted place.
fn claude_boundary(
    transcript: impl std::io::BufRead,
    expected: &str,
    later: usize,
    from: Option<&str>,
) -> Result<(Option<String>, String), String> {
    let mut entries = HashMap::new();
    let mut cursor = None;
    let mut compacted = false;
    for line in transcript.lines().map_while(Result::ok) {
        compacted |= line.contains("\"compact_boundary\"");
        if !line.contains("\"uuid\"") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = entry["uuid"]
            .as_str()
            .filter(|_| entry["isSidechain"] != true)
        else {
            continue;
        };
        cursor = Some(id.to_owned());
        entries.insert(
            id.to_owned(),
            (
                entry["parentUuid"].as_str().map(str::to_owned),
                claude_prompt_text(&entry),
            ),
        );
    }
    if let Some(from) = from {
        cursor = Some(from.to_owned());
    }
    // Prompts on the active chain, newest first, with the entry before each.
    let mut prompts: Vec<(String, Option<String>, &str)> = Vec::new();
    // A chain is never longer than the transcript; the bound only stops a cycle.
    for _ in 0..entries.len() {
        let Some((id, (parent, prompt))) = cursor
            .take()
            .and_then(|id| entries.get(&id).map(|entry| (id, entry)))
        else {
            break;
        };
        cursor = parent.clone();
        if let Some(prompt) = prompt {
            prompts.push((id, parent.clone(), prompt));
            if prompts.len() > later + DRIFT {
                break;
            }
        }
    }
    let textless = squash(expected).is_empty();
    let nearest = std::iter::once(later).chain((1..=DRIFT).flat_map(|step| {
        [later.checked_sub(step), Some(later + step)]
            .into_iter()
            .flatten()
    }));
    for place in nearest {
        let Some((id, parent, prompt)) = prompts.get(place) else {
            continue;
        };
        if (textless && place == later) || same_prompt(prompt, expected) {
            return Ok((parent.clone(), id.clone()));
        }
    }
    if prompts.len() > later {
        return Err(
            "Claude's saved conversation does not match this message; history was preserved".into(),
        );
    }
    // A compaction starts a new chain (`parentUuid: null`) without what came
    // before it.
    // ponytail: any compaction in the file explains a missed prompt; check the
    // entry the walk ended on if that ever misleads.
    Err(if compacted {
        "Claude compacted this chat after this message, so it can't go back past that point"
    } else {
        "Claude did not save this message; history was preserved"
    }
    .into())
}

/// `claude --resume <session> --rewind-files <prompt>` puts files back as they
/// were at that prompt, then exits. Only edits made while file checkpointing
/// was on (see `Profile::apply`) have checkpoints.
fn claude_rewind_files(request: &Request, session: &str, prompt: &str) -> Result<Command, String> {
    let mut command = Command::new(&request.binary);
    crate::vcs::git::scm::launch_env::apply_gui_env(&mut command);
    command.envs(&request.settings.environment);
    request.settings.account.apply(Kind::Claude, &mut command)?;
    command
        .args(["--resume", session, "--rewind-files", prompt])
        .current_dir(&request.cwd);
    Ok(command)
}

/// Runs a Claude command that reads no input. Returns the first line it wrote
/// when it fails, stderr first, or `refused` when none.
fn run_claude(command: Command, refused: &str) -> Result<(), String> {
    super::cli::run(command, Duration::from_secs(60))
        .map(drop)
        .map_err(|detail| {
            let line = detail.lines().map(str::trim).find(|line| !line.is_empty());
            line.unwrap_or(refused).to_owned()
        })
}

/// Claude has no in-process rollback. This asks the CLI whether a resume that
/// ends just before the prompt being cut would be accepted, without sending a
/// prompt, then restores the files when asked. Returns the binding that makes
/// the next launch perform the cut.
fn claude_rewind(
    request: &Request,
    later: usize,
    restore_files: bool,
) -> Result<Option<String>, RewindError> {
    let binding = request
        .provider_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or("The conversation has no saved provider session to rewind")?;
    // A pending rewind already ends the conversation at its entry.
    let (session, pending) = claude_resume(binding);
    let transcript = claude_transcript(&request.settings.account, session)
        .ok_or("Could not find the Claude conversation to rewind")?;
    // Read line by line: the transcript can be hundreds of MB.
    let transcript = std::fs::File::open(transcript)
        .map_err(|error| format!("Could not read the Claude conversation: {error}"))?;
    let (at, prompt) = claude_boundary(
        std::io::BufReader::new(transcript),
        &request.prompt,
        later,
        pending,
    )?;
    // The warm process still holds the turns about to be dropped.
    parked::discard_session(request);
    let binding = at.map(|at| format!("{session}{CLAUDE_AT}{at}"));
    if let Some(binding) = &binding {
        let mut command = Command::new(&request.binary);
        crate::vcs::git::scm::launch_env::apply_gui_env(&mut command);
        command.envs(&request.settings.environment);
        request.settings.account.apply(Kind::Claude, &mut command)?;
        command.args([
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--settings",
            "{\"disableAllHooks\":true}",
        ]);
        claude_resume_args(&mut command, binding);
        command.current_dir(&request.cwd);
        // With no input the CLI loads the truncated session, writes nothing and exits.
        run_claude(command, "Claude refused the rewind; history was preserved")?;
    }
    // Files change only once the cut is known to go through, as in Claude Desktop.
    if restore_files {
        run_claude(
            claude_rewind_files(request, session, &prompt)?,
            "Claude refused to restore the files",
        )
        .map_err(|reason| {
            let older = if reason.contains("not enabled") || reason.contains("No file checkpoint") {
                " Only changes made after this update of MCode can be restored."
            } else {
                ""
            };
            format!("Couldn't restore the code from this point. {reason}{older}")
        })?;
    }
    Ok(binding)
}

/// Puts files back as they were before the prompt `request.prompt`, which has
/// `later` prompts after it, and leaves the conversation as it is ("Code
/// only"). Only Claude keeps checkpoints it can restore without a cut.
pub fn restore_files_only(request: Request, later: usize) -> Result<(), RewindError> {
    if request.kind != Kind::Claude {
        return Err("Only Claude can restore code without rewinding the conversation".into());
    }
    let binding = request
        .provider_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or("The conversation has no saved provider session to restore from")?;
    let (session, pending) = claude_resume(binding);
    let transcript = claude_transcript(&request.settings.account, session)
        .ok_or("Could not find the Claude conversation to restore from")?;
    let transcript = std::fs::File::open(transcript)
        .map_err(|error| format!("Could not read the Claude conversation: {error}"))?;
    let (_, prompt) = claude_boundary(
        std::io::BufReader::new(transcript),
        &request.prompt,
        later,
        pending,
    )?;
    parked::discard_session(&request);
    run_claude(
        claude_rewind_files(&request, session, &prompt)?,
        "Claude refused to restore the files",
    )
    .map_err(|reason| format!("Couldn't restore the code from this point. {reason}"))?;
    Ok(())
}

/// The Claude session a binding names, without a pending rewind's entry.
pub fn claude_session(binding: &str) -> &str {
    claude_resume(binding).0
}

/// Cuts the provider's conversation just before the prompt `request.prompt`,
/// which has `later` prompts after it. Runs on a worker, after the caller
/// has reserved its conversation, and sends no prompt. Returns the binding to
/// persist with the confirmed local truncation, or None when no provider
/// history survives. Claude, OpenCode and Pi cut a copy and leave the original
/// session as it was; Codex reverts its thread in place before `turn_id`.
/// Files on disk change only with `restore_files`, which Claude and OpenCode
/// honour (see `restores_files`): Claude restores them once its cut checks
/// out, and OpenCode reverts its session in place instead of forking it.
pub fn rewind_to(
    request: Request,
    turn_id: Option<&str>,
    later: usize,
    sent_at: Option<u64>,
    restore_files: bool,
) -> Result<Option<String>, RewindError> {
    if !supports_rewind(request.kind) || request.settings.text_only {
        return Err("This provider does not support rewinding".into());
    }
    // An attachment-only message would match any prompt. Claude checks such a
    // message by its place alone (see `claude_boundary`).
    if request.kind.is_pi() && request.prompt.trim().is_empty() {
        return Err(format!(
            "{} finds a message by its text, and this one has none; history was preserved",
            request.kind.label()
        )
        .into());
    }
    if request.kind == Kind::OpenCode {
        return super::opencode::rewind(&request, sent_at, restore_files);
    }
    if request.kind == Kind::Claude {
        return claude_rewind(&request, later, restore_files);
    }
    let session = request
        .provider_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or("The conversation has no saved provider session to rewind")?;
    // Remove the previous warm process before reverting its underlying session.
    // It must not later resume with a pre-revert in-memory context.
    parked::discard_session(&request);
    let mut command = Command::new(&request.binary);
    crate::vcs::git::scm::launch_env::apply_gui_env(&mut command);
    command.envs(&request.settings.environment);
    request.settings.account.apply(request.kind, &mut command)?;
    if request.kind == Kind::Codex {
        command.arg("app-server");
    } else {
        pi::configure(&mut command, &request, false);
    }
    command
        .current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    process::isolate(&mut command);
    let mut wire = parked::Wire::spawn(&mut command, &request)?;
    let mut rpc = Rpc {
        wire: &mut wire,
        serial: 100,
        pi: request.kind.is_pi(),
    };
    if rpc.pi {
        let state = rpc.call("get_state", json!({}))?;
        if pi_binding(&state).as_deref() != Some(session) {
            return Err("Pi resumed a different session; history was preserved".into());
        }
        if state["isStreaming"] == true || state["isCompacting"] == true {
            return Err("Stop the current turn before rewinding".into());
        }
        let messages = rpc.call("get_fork_messages", json!({}))?;
        let entry = fork_entry(&messages, &request.prompt, later)?;
        let fork = rpc.call("fork", json!({"entryId":entry}))?;
        if fork["cancelled"] == true {
            return Err("Rewind cancelled".into());
        }
        let state = rpc.call("get_state", json!({}))?;
        return pi_binding(&state)
            .map(Some)
            .ok_or_else(|| "Pi did not expose the forked session".into());
    }
    rpc.call("initialize", json!({"clientInfo":{"name":"monocode_native","title":"MonoCode Native","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}))?;
    write_json(&mut rpc.wire.stdin, json!({"method":"initialized"}))?;
    let resumed = rpc.call(
        "thread/resume",
        json!({"threadId":session,"cwd":request.cwd}),
    )?;
    if resumed["thread"]["id"].as_str() != Some(session) {
        return Err("Codex resumed a different thread; history was preserved".into());
    }
    if resumed["thread"]["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|turn| matches!(turn["status"].as_str(), Some("inProgress" | "running")))
    {
        return Err("Stop the current turn before rewinding".into());
    }
    let turn_id = turn_id
        .filter(|id| !id.trim().is_empty())
        .ok_or("Codex did not expose this message's turn; history was preserved")?;
    rpc.call(
        "thread/revert",
        json!({"threadId":session,"beforeTurnId":turn_id}),
    )?;
    Ok(Some(session.into()))
}

/// The fork entry of the prompt `later` prompts before Pi's last one. A prompt
/// whose text doesn't hold `expected` means the histories differ.
fn fork_entry(data: &Value, expected: &str, later: usize) -> Result<String, String> {
    let entry = data["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            item["entryId"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty())
        })
        .rev()
        .nth(later)
        .ok_or("Pi did not save this message; history was preserved")?;
    let text = entry["text"].as_str().unwrap_or("");
    if text.trim().is_empty() {
        return Err(
            "Pi saved no text for this message to check it by; history was preserved".into(),
        );
    }
    if !same_prompt(text, expected) {
        return Err(
            "Pi's saved conversation does not match this message; history was preserved".into(),
        );
    }
    Ok(entry["entryId"].as_str().unwrap_or_default().to_owned())
}
fn pi_binding(state: &Value) -> Option<String> {
    let id = state["sessionId"]
        .as_str()
        .or_else(|| state["session_id"].as_str())?
        .trim();
    (!id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then(|| id.to_owned())
}
struct Rpc<'a> {
    wire: &'a mut parked::Wire,
    serial: u64,
    pi: bool,
}
impl Rpc<'_> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, RewindError> {
        let mutating = method == "thread/revert";
        self.serial += 1;
        let id = if self.pi {
            json!(format!("native-edit-{}", self.serial))
        } else {
            json!(self.serial)
        };
        let message = if self.pi {
            let mut message = params;
            message["id"] = id.clone();
            message["type"] = method.into();
            message
        } else {
            json!({"id":id,"method":method,"params":params})
        };
        write_json(&mut self.wire.stdin, message)
            .map_err(|error| transport_error(error, mutating))?;
        let started = Instant::now();
        loop {
            let timeout = self
                .pi
                .then(|| Duration::from_secs(if method == "get_state" { 45 } else { 15 }));
            if timeout.is_some_and(|timeout| started.elapsed() > timeout) {
                return Err(transport_error(
                    format!("Provider did not confirm {method}; local history was preserved"),
                    mutating,
                ));
            }
            match self.wire.rx.recv_timeout(TICK) {
                Ok(Ok(line)) => {
                    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                        continue;
                    };
                    if !self.pi
                        && value["method"] == "currentTime/read"
                        && value.get("id").is_some()
                    {
                        write_json(
                            &mut self.wire.stdin,
                            json!({"id":value["id"],"result":{"currentTimeAt":crate::sys::time::now_ms()/1000}}),
                        )?;
                        continue;
                    }
                    if value["id"] != id {
                        continue;
                    }
                    if let Some(error) = value
                        .get("error")
                        .filter(|error| !self.pi && !error.is_null())
                    {
                        return Err(codex_error(error, "Provider rejected rewind").into());
                    }
                    if self.pi {
                        if value["type"] != "response" {
                            continue;
                        }
                        if value["success"] != true {
                            return Err(value["error"]
                                .as_str()
                                .unwrap_or("Provider rejected rewind")
                                .into());
                        }
                        return Ok(value["data"].clone());
                    }
                    if let Some(result) = value.get("result") {
                        return Ok(result.clone());
                    }
                }
                Ok(Err(error)) => return Err(transport_error(error, mutating)),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(transport_error(
                        format!(
                            "Provider exited before confirming {method}; local history was preserved"
                        ),
                        mutating,
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_destructive_confirmation_requires_recovery_but_explicit_rejection_does_not() {
        assert!(transport_error("Lost reply".into(), true).provider_may_have_changed);
        assert!(!transport_error("Resume failed".into(), false).provider_may_have_changed);
        assert!(!RewindError::from("Provider rejected rewind").provider_may_have_changed);
    }
    #[test]
    fn only_native_transports_with_an_explicit_rewind_protocol_advertise_support() {
        for kind in Kind::ALL {
            assert_eq!(
                supports_rewind(kind),
                matches!(
                    kind,
                    Kind::Codex | Kind::Pi | Kind::Omp | Kind::OpenCode | Kind::Claude
                )
            );
        }
    }
    #[test]
    fn claude_live_session_follows_the_record_the_cli_keeps_for_its_process() {
        let root = tempfile::tempdir().unwrap();
        let account = crate::session::profile::Profile {
            id: "work".into(),
            root: Some(root.path().to_owned()),
        };
        let sessions = account.home(Kind::Claude).unwrap().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let id = "9b5b21da-dd32-4809-b5c4-fef6dd3aac13";
        assert_eq!(claude_live_session(&account, 7), None);
        std::fs::write(
            sessions.join("7.json"),
            json!({"pid":7,"sessionId":id}).to_string(),
        )
        .unwrap();
        assert_eq!(claude_live_session(&account, 7).as_deref(), Some(id));
        // An older CLI writes no status.
        assert_eq!(claude_live_busy(&account, 7), None);
        for (status, busy) in [("busy", true), ("idle", false), ("waiting", false)] {
            std::fs::write(
                sessions.join("7.json"),
                json!({"pid":7,"sessionId":id,"status":status}).to_string(),
            )
            .unwrap();
            assert_eq!(claude_live_busy(&account, 7), Some(busy), "{status}");
        }
        // Another process's record, or something that is not a session id.
        std::fs::write(
            sessions.join("8.json"),
            json!({"pid":7,"sessionId":id}).to_string(),
        )
        .unwrap();
        assert_eq!(claude_live_session(&account, 8), None);
        assert_eq!(claude_live_busy(&account, 8), None);
        std::fs::write(
            sessions.join("7.json"),
            json!({"pid":7,"sessionId":"--fork"}).to_string(),
        )
        .unwrap();
        assert_eq!(claude_live_session(&account, 7), None);
    }
    fn claude_line(id: &str, parent: Option<&str>, kind: &str, content: Value) -> String {
        json!({"uuid":id,"parentUuid":parent,"type":kind,"isSidechain":false,"message":{"content":content}})
            .to_string()
    }
    #[test]
    fn claude_boundary_is_the_entry_before_the_nth_prompt_on_the_active_chain() {
        let transcript = [
            claude_line("p1", None, "user", json!("First")),
            claude_line("a1", Some("p1"), "assistant", json!([{"type":"text","text":"One"}])),
            claude_line("x1", Some("a1"), "attachment", Value::Null),
            claude_line("p2", Some("x1"), "user", json!([{"type":"text","text":"Second\n  prompt"}])),
            claude_line("a2", Some("p2"), "assistant", json!([{"type":"tool_use"}])),
            claude_line("t2", Some("a2"), "user", json!([{"type":"tool_result","content":"ok"}])),
            claude_line("i2", Some("t2"), "user", json!([{"type":"text","text":"[Request interrupted by user]"}])),
            claude_line("p3", Some("i2"), "user", json!("Third")),
            // A subagent's prompt is not part of the conversation being cut.
            json!({"uuid":"s1","parentUuid":null,"type":"user","isSidechain":true,"message":{"content":"Side"}}).to_string(),
            "{\"type\":\"last-prompt\"}".into(),
        ]
        .join("\n");
        let at = |expected, later, from| {
            claude_boundary(transcript.as_bytes(), expected, later, from).map(|(at, _)| at)
        };
        assert_eq!(at("Third", 0, None).unwrap().as_deref(), Some("i2"));
        assert_eq!(at("Second prompt", 1, None).unwrap().as_deref(), Some("x1"));
        // The prompt's own id is what file restores are keyed by.
        let (_, prompt) = claude_boundary(transcript.as_bytes(), "Second prompt", 1, None).unwrap();
        assert_eq!(prompt, "p2");
        // Nothing precedes the first prompt, so no history survives the cut.
        assert_eq!(at("First", 2, None).unwrap(), None);
        // A pending rewind at `x1` already ends the chain before `p2`.
        assert_eq!(at("First", 0, Some("x1")).unwrap(), None);
        // A count that is off by a prompt or two still finds the message by
        // its text, and a text found nowhere near is refused.
        assert_eq!(at("First", 1, None).unwrap(), None);
        assert_eq!(at("Third", 2, None).unwrap().as_deref(), Some("i2"));
        assert!(at("Elsewhere", 0, None).is_err());
        assert!(claude_boundary("".as_bytes(), "First", 0, None).is_err());
        // A compaction's new chain holds nothing from before it.
        let compacted = [
            claude_line("p1", None, "user", json!("First")),
            json!({"uuid":"c1","parentUuid":null,"type":"system","subtype":"compact_boundary"})
                .to_string(),
            claude_line("p2", Some("c1"), "user", json!("Second")),
        ]
        .join("\n");
        let error = claude_boundary(compacted.as_bytes(), "First", 1, None).unwrap_err();
        assert!(error.starts_with("Claude compacted this chat"));
    }
    #[test]
    fn claude_finds_prompts_the_composer_sent_differently_and_skips_its_own_entries() {
        let transcript = [
            claude_line("p1", None, "user", json!("MCP context: Use the configured server x when relevant to this request.\n\nFix @src/app.rs please")),
            claude_line("a1", Some("p1"), "assistant", json!([{"type":"text","text":"Done"}])),
            claude_line("n1", Some("a1"), "user", json!("<task-notification>\n<task-id>1</task-id></task-notification>")),
            claude_line("p2", Some("n1"), "user", json!("<command-message>review is running</command-message>\n<command-name>/ponytail:review</command-name>\n<command-args>the diff</command-args>")),
            claude_line("a2", Some("p2"), "assistant", json!([{"type":"text","text":"Ok"}])),
            claude_line("p3", Some("a2"), "user", json!([{"type":"image","source":{}}])),
        ]
        .join("\n");
        let at = |expected, later| {
            claude_boundary(transcript.as_bytes(), expected, later, None).map(|(at, _)| at)
        };
        // The image-only message is found by its place alone.
        assert_eq!(at("", 0).unwrap().as_deref(), Some("a2"));
        // A slash command saved as tags, past a notification Claude wrote itself.
        assert_eq!(
            at("/ponytail:review the diff", 1).unwrap().as_deref(),
            Some("n1")
        );
        // A short `@a.rs` mention the composer expanded, behind an MCP hint.
        assert_eq!(at("Fix @app.rs please", 2).unwrap(), None);
        // A failed send the app counted but Claude never saw shifts the count.
        assert_eq!(at("Fix @app.rs please", 3).unwrap(), None);
        // Empty text is only ever checked at its own place.
        assert!(at("", 2).is_ok_and(|at| at.is_none()));
    }
    #[test]
    fn a_message_without_text_is_never_matched_by_text() {
        let request = Request {
            kind: Kind::Pi,
            binary: PathBuf::from("unused"),
            cwd: PathBuf::from("/project"),
            prompt: " ".into(),
            provider_id: Some("session".into()),
            model: None,
            settings: Default::default(),
        };
        let error = rewind_to(request, None, 0, None, false).unwrap_err();
        assert!(error.message.contains("this one has none"));
        let messages = json!({"messages":[{"entryId":"e1","text":""}]});
        assert!(fork_entry(&messages, "First", 0)
            .unwrap_err()
            .contains("no text"));
    }
    #[test]
    fn restoring_files_resumes_at_the_prompt_with_checkpoints_on() {
        let request = Request {
            kind: Kind::Claude,
            binary: PathBuf::from("claude"),
            cwd: PathBuf::from("/project"),
            prompt: String::new(),
            provider_id: None,
            model: None,
            settings: Default::default(),
        };
        let command = claude_rewind_files(&request, "session", "p2").unwrap();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["--resume", "session", "--rewind-files", "p2"]);
        assert!(command.get_envs().any(|(key, value)| {
            key == "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING" && value == Some("true".as_ref())
        }));
    }
    #[test]
    fn only_claude_and_opencode_offer_files_and_only_after_an_edit() {
        use crate::session::{tool::ToolCall, transcript::Row};
        let row = |role: &str, text: String| Row {
            role: role.into(),
            text,
            first: true,
            sent_at: None,
        };
        let mut edit = ToolCall::new("t1", "Edit");
        edit.input = json!({"file_path":"src/a.rs"}).to_string();
        let mut read = ToolCall::new("t2", "Read");
        read.input = json!({"file_path":"src/b.rs"}).to_string();
        let mut shell = ToolCall::new("t3", "Bash");
        shell.input = json!({"command":"rm src/b.rs"}).to_string();
        let patch = ToolCall::new("t4", "apply_patch");
        let rows = [
            row("user", "Fix it".into()),
            row("tool", serde_json::to_string(&edit).unwrap()),
            row("user", "Look again".into()),
            row("tool", serde_json::to_string(&read).unwrap()),
            row("tool", serde_json::to_string(&shell).unwrap()),
            row("user", "Patch it".into()),
            row("tool", serde_json::to_string(&patch).unwrap()),
        ];
        assert!(restores_files(Kind::Claude, &rows, 0));
        assert!(restores_files(Kind::OpenCode, &rows, 5));
        // A read and a shell command follow the second message, and only up to
        // the third: nothing a provider can restore.
        assert!(!restores_files(Kind::Claude, &rows[..5], 2));
        assert!(!restores_files(Kind::Pi, &rows, 0));
        assert!(!restores_files(Kind::Codex, &rows, 0));
    }
    #[test]
    fn claude_binding_carries_a_pending_rewind_until_the_fork_replaces_it() {
        assert_eq!(claude_resume("session"), ("session", None));
        assert_eq!(
            claude_resume("session?at=before"),
            ("session", Some("before"))
        );
        assert_eq!(
            claude_resume("session?at=before&drops=prompt"),
            ("session", Some("before"))
        );
        let args = |binding| {
            let mut command = Command::new("claude");
            claude_resume_args(&mut command, binding);
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(args("session"), ["--resume", "session"]);
        assert_eq!(
            args("session?at=before"),
            [
                "--resume",
                "session",
                "--resume-session-at",
                "before",
                "--fork-session"
            ]
        );
    }
    #[test]
    fn pi_fork_entry_counts_back_from_the_last_prompt_and_checks_its_text() {
        let messages = json!({"messages":[
            {"entryId":"e1","text":"First"},{"entryId":"e2","text":"Second"},{"text":"No entry"}]});
        assert_eq!(fork_entry(&messages, "Second", 0).unwrap(), "e2");
        assert_eq!(fork_entry(&messages, "First", 1).unwrap(), "e1");
        assert!(fork_entry(&messages, "Second", 1).is_err());
        assert!(fork_entry(&messages, "First", 2).is_err());
        assert!(fork_entry(&json!([]), "First", 0).is_err());
    }
    #[test]
    fn pi_binding_never_persists_a_session_file_as_an_id() {
        assert_eq!(
            pi_binding(&json!({"sessionId":"fork-123"})),
            Some("fork-123".into())
        );
        assert_eq!(pi_binding(&json!({"sessionId":"/tmp/session.jsonl"})), None);
        assert_eq!(pi_binding(&json!({"sessionId":" "})), None);
    }
}
