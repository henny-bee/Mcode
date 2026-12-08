//! A Claude session shown as the Claude Code CLI itself, in place of the
//! transcript and composer. The CLI owns the conversation; this view starts it,
//! names the session from its first message and offers a restart when it exits.
use super::*;
use crate::terminal::{Program, Terminal, TerminalEvent};
use gpui::{App, FocusHandle, Task};
use monocode_core::provider;
use std::time::Duration;

pub(super) struct State {
    terminal: Entity<Terminal>,
    _events: Subscription,
    _follow: Task<()>,
}

impl Conversation {
    /// New Claude sessions run in the CLI unless started as a chat; one that
    /// started there stays there. Sessions with a chat history here, Monos and
    /// remote hosts keep the chat.
    pub(super) fn claude_terminal_wanted(&self, cx: &App) -> bool {
        Kind::from_id(&self.summary.provider) == Kind::Claude
            && self.settings.mono.is_none()
            && !self.is_remote()
            && (self.settings.terminal
                || !self.settings.chat
                    && !self.summary.has_messages
                    && cx
                        .try_global::<crate::ui::preferences::Preferences>()
                        .is_some_and(|preferences| preferences.claude_terminal))
    }

    /// Whether this tab shows the CLI (`Some(true)`) or the chat
    /// (`Some(false)`); None for sessions that have only the chat.
    pub(crate) fn claude_mode(&self, cx: &App) -> Option<bool> {
        (Kind::from_id(&self.summary.provider) == Kind::Claude
            && self.settings.mono.is_none()
            && !self.is_remote())
        .then(|| self.claude_terminal_wanted(cx))
    }

    /// Why the mode can't change now, if it can't.
    pub(crate) fn claude_mode_blocked(&self) -> Option<&'static str> {
        if self.switching_mode {
            Some("Opening as chat…")
        } else if self.busy || self.editing_last_turn.active {
            Some("Claude is working. Switch when it finishes.")
        } else {
            None
        }
    }

    /// Shows this Claude session in the CLI or as a chat. The conversation is
    /// the same either way: the CLI resumes the chat's session, and the chat
    /// reads what the CLI wrote.
    pub(crate) fn switch_claude_mode(&mut self, terminal: bool, cx: &mut Context<Self>) {
        if self.claude_mode(cx) != Some(!terminal) || self.claude_mode_blocked().is_some() {
            return;
        }
        if terminal {
            self.settings.terminal = true;
            self.settings.chat = false;
            self.save_settings(cx);
            cx.emit(SessionChanged);
            cx.notify();
            return;
        }
        // Read before the CLI stops: a `/clear` or `/resume` typed in it may
        // have moved it to another session.
        let account = self.settings.account.clone();
        let live = self.claude_terminal.as_ref().and_then(|state| {
            provider::claude_live_session(&account, state.terminal.read(cx).pid())
        });
        let binding = live.or_else(|| self.summary.provider_id.clone());
        // Dropping the terminal hangs up the CLI; dropping a start cancels it.
        self.claude_terminal = None;
        self.claude_start = None;
        self.switching_mode = true;
        let store = self.store.clone();
        let id = self.summary.id;
        let work = cx.background_executor().spawn(async move {
            let rows = match binding.as_deref().and_then(|binding| {
                provider::claude_transcript(&account, provider::claude_session(binding))
                    .map(|path| (path, binding))
            }) {
                Some((path, binding)) => provider::claude_history(&path, binding)?,
                None => Vec::new(),
            };
            let mut store = locked(&store)?;
            store.replace_rows(id, &rows)?;
            if let Some(binding) = &binding {
                store.provider_id(id, binding)?;
            }
            Ok::<_, String>((binding, !rows.is_empty()))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.switching_mode = false;
                match result {
                    Ok((binding, has_messages)) => {
                        this.summary.provider_id = binding;
                        this.summary.has_messages |= has_messages;
                        this.settings.terminal = false;
                        this.settings.chat = true;
                        this.settings.turns.clear();
                        this.save_settings(cx);
                        this.history_unloaded = true;
                        this.reload_history(cx);
                    }
                    // The CLI starts again on the next frame, on the same session.
                    Err(error) => this.status = error,
                }
                cx.emit(SessionChanged);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What this session did, read from the files Claude Code writes, so only
    /// local Claude sessions have it, in the CLI or in the chat view.
    pub(crate) fn claude_activity(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::chat::claude::panels::ClaudeActivity>> {
        if Kind::from_id(&self.summary.provider) != Kind::Claude
            || self.settings.mono.is_some()
            || self.is_remote()
        {
            return None;
        }
        let me = cx.entity().downgrade();
        Some(
            self.claude_activity
                .get_or_insert_with(|| {
                    cx.new(|cx| crate::chat::claude::panels::ClaudeActivity::new(me, cx))
                })
                .clone(),
        )
    }

    /// The account, Claude session id and working folder the activity
    /// panels read, and whether the model has a 1M window; none until Claude
    /// has a session.
    pub(crate) fn claude_source(
        &self,
    ) -> Option<(
        monocode_core::session::profile::Profile,
        String,
        String,
        bool,
    )> {
        Some((
            self.settings.account.clone(),
            // A pending rewind's `?at=` suffix is not part of the file name.
            provider::claude_session(self.summary.provider_id.as_deref()?).to_owned(),
            self.execution_cwd().to_owned(),
            self.model
                .as_deref()
                .is_some_and(|model| model.to_ascii_lowercase().ends_with("[1m]")),
        ))
    }

    /// Types a phone's message into the running CLI, which owns the
    /// conversation; false when no CLI is running. Attachments go in as their
    /// paths, which Claude Code turns into images as it does dropped files.
    pub(super) fn submit_to_claude_terminal(
        &mut self,
        prompt: &str,
        attachments: &[std::path::PathBuf],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = &self.claude_terminal else {
            return false;
        };
        if state.terminal.read(cx).exited {
            return false;
        }
        let text = attachments
            .iter()
            .map(|path| path.display().to_string())
            .chain((!prompt.is_empty()).then(|| prompt.to_owned()))
            .collect::<Vec<_>>()
            .join(" ");
        state
            .terminal
            .update(cx, |terminal, cx| terminal.submit(&text, cx));
        true
    }

    /// What the keyboard should reach when this session becomes active.
    pub(crate) fn session_focus(&self, cx: &App) -> FocusHandle {
        match &self.claude_terminal {
            Some(state) => state.terminal.focus_handle(cx),
            None => self.input.focus_handle(cx),
        }
    }

    /// The CLI filling the session area, started on first use.
    pub(super) fn claude_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.claude_terminal_wanted(cx) {
            return None;
        }
        // Saved settings name the account and whether the session began here.
        if !self.loaded {
            return Some(div().size_full().into_any());
        }
        let note = |text: SharedString| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .items_center()
                .justify_center()
                .text_color(gpui::rgb(MUTED))
                .child(text)
        };
        if self.switching_mode {
            return Some(note("Opening as chat…".into()).into_any());
        }
        if self.claude_terminal.is_none() {
            match &self.claude_start {
                None => self.begin_claude_terminal(cx),
                Some(Ok(_)) => {}
                Some(Err(error)) => {
                    return Some(
                        note(error.clone().into())
                            .child(Self::claude_restart("Try again", cx))
                            .into_any(),
                    );
                }
            }
            return Some(note("Opening Claude Code…".into()).into_any());
        }
        let terminal = self.claude_terminal.as_ref()?.terminal.clone();
        // The composer is not shown, so focus meant for it belongs to the CLI.
        if self.input.focus_handle(cx).is_focused(window) {
            window.focus(&terminal.focus_handle(cx), cx);
        }
        let exited = terminal.read(cx).exited;
        Some(
            div()
                .relative()
                .size_full()
                // No fill of its own: the pane's card, glass and chat
                // background show behind the CLI as behind any session.
                .child(terminal.cached(StyleRefinement::default().size_full()))
                .when(exited, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom_3()
                            .right_3()
                            .child(Self::claude_restart("Restart Claude Code", cx)),
                    )
                })
                .into_any(),
        )
    }

    /// Starts the CLI over, after it exits or after a start that failed.
    fn claude_restart(label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("restart-claude-terminal")
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(gpui::rgb(MUTED))
            .text_color(gpui::rgb(TEXT))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(|this, _, window, cx| {
                this.claude_terminal = None;
                this.claude_start = None;
                // The next render hands this focus to the new terminal.
                window.focus(&this.input.focus_handle(cx), cx);
                cx.notify();
            }))
    }

    /// Finding the CLI scans every PATH folder and finding the transcript
    /// every Claude project folder, so both run off the UI thread.
    fn begin_claude_terminal(&mut self, cx: &mut Context<Self>) {
        // The account decides which projects folder holds the transcript.
        self.attach_account(cx);
        let account = self.settings.account.clone();
        let file = self
            .summary
            .provider_id
            .as_deref()
            .map(|session| provider::claude_resume(session).0.to_owned());
        let lookup = cx.background_executor().spawn(async move {
            let binary = provider::resolve(Kind::Claude);
            let saved =
                file.is_some_and(|file| provider::claude_transcript(&account, &file).is_some());
            (binary, saved)
        });
        self.claude_start = Some(Ok(cx.spawn(async move |this, cx| {
            let (binary, saved) = lookup.await;
            let _ = this.update(cx, |this, cx| {
                this.claude_start = match this.start_claude_terminal(binary, saved, cx) {
                    Ok(state) => {
                        this.claude_terminal = Some(state);
                        None
                    }
                    Err(error) => Some(Err(error)),
                };
                cx.notify();
            });
        })));
    }

    /// `saved`: Claude already wrote this session's transcript.
    fn start_claude_terminal(
        &mut self,
        binary: Option<std::path::PathBuf>,
        saved: bool,
        cx: &mut Context<Self>,
    ) -> Result<State, String> {
        let binary = binary
            .ok_or("The Claude Code executable was not found. Set it in Settings, Providers.")?;
        let mut account = std::process::Command::new(&binary);
        self.settings.account.apply(Kind::Claude, &mut account)?;
        let env = account
            .get_envs()
            .filter_map(|(key, value)| {
                Some((key.to_str()?.to_owned(), value?.to_str()?.to_owned()))
            })
            .collect();
        let session = match self.summary.provider_id.clone() {
            Some(session) => session,
            None => {
                let session = provider::claude_session_id();
                locked(&self.store)?.provider_id(self.summary.id, &session)?;
                self.summary.provider_id = Some(session.clone());
                session
            }
        };
        if !self.settings.terminal {
            self.settings.terminal = true;
            self.save_settings(cx);
        }
        // Claude saves a session with its first message; until then the id is
        // still free to start with.
        // A chat rewound before switching here resumes at its cut, as a fork.
        let (file, at) = provider::claude_resume(&session);
        let flag = if saved { "--resume" } else { "--session-id" };
        let mut args = vec![flag.into(), file.to_owned()];
        if let Some(at) = at.filter(|_| flag == "--resume") {
            args.extend([
                "--resume-session-at".into(),
                at.into(),
                "--fork-session".into(),
            ]);
        }
        // The model picked for the session; without one the CLI uses its own.
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        let program = Program {
            path: binary.to_string_lossy().into_owned(),
            args,
            env,
        };
        let cwd = self.execution_cwd().to_owned();
        let terminal = cx.new(|cx| Terminal::program(cwd, program, cx));
        let events = cx.subscribe(&terminal, |_, _, _: &TerminalEvent, cx| cx.notify());
        let pid = terminal.read(cx).pid();
        let account = self.settings.account.clone();
        let mut named = self.summary.has_messages;
        let follow = cx.spawn(async move |this, cx| {
            let mut session = session;
            // The session file last read, its length then, and what it showed.
            let mut turn: Option<(String, std::path::PathBuf, u64, bool)> = None;
            // ponytail: polls every few seconds; a file watcher if many idle
            // tabs make it show.
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let (account, bound) = (account.clone(), session.clone());
                let (live, prompt, busy, read) = cx
                    .background_executor()
                    .spawn(async move {
                        // A `/clear` or `/resume` typed in the CLI moves it to
                        // another session; the tab goes with it.
                        let live = provider::claude_live_session(&account, pid).unwrap_or(bound);
                        // Once named, the transcript is not read again.
                        let prompt = (!named)
                            .then(|| provider::claude_first_prompt(&account, &live))
                            .flatten();
                        // The CLI's own status tells a turn from a permission
                        // prompt or question waiting for you, which the session
                        // file can't. Older CLIs write none; the file stands in.
                        let busy = provider::claude_live_busy(&account, pid);
                        // Read again only once the file grew or the CLI moved.
                        let path = match &turn {
                            _ if busy.is_some() => None,
                            Some((id, path, ..)) if *id == live => Some(path.clone()),
                            _ => provider::claude_transcript(&account, &live),
                        };
                        let read = path.map(|path| {
                            let len = std::fs::metadata(&path).map_or(0, |m| m.len());
                            let running = match turn {
                                Some((ref id, _, was, running)) if *id == live && was == len => {
                                    running
                                }
                                _ => provider::claude_turn_running(&path).unwrap_or(false),
                            };
                            (live.clone(), path, len, running)
                        });
                        (live, prompt, busy, read)
                    })
                    .await;
                let running = busy.unwrap_or_else(|| read.as_ref().is_some_and(|read| read.3));
                turn = read;
                let followed = this.update(cx, |this, cx| {
                    this.claude_terminal_bound(&live, cx);
                    this.cli_turn_seen(running, cx);
                    if let Some(prompt) = prompt {
                        this.claude_terminal_named(&prompt, cx);
                    }
                    this.summary.has_messages
                });
                match followed {
                    Ok(has_messages) => named = has_messages,
                    Err(_) => break,
                }
                session = live;
            }
        });
        Ok(State {
            terminal,
            _events: events,
            _follow: follow,
        })
    }

    /// Starts or ends the CLI's turn as the CLI reports it, so the
    /// sidebar's Working card and marks follow a session run in the CLI.
    /// Hangs up the CLI of a chat no tab shows anymore, unless a turn is
    /// running in it. Each CLI holds a few hundred MB; showing the chat again
    /// starts one that resumes the conversation.
    pub(crate) fn release_claude_terminal(&mut self) {
        if self.cli_turn.is_none() && !self.busy && !self.switching_mode {
            self.claude_terminal = None;
            self.claude_start = None;
        }
    }

    fn cli_turn_seen(&mut self, running: bool, cx: &mut Context<Self>) {
        let exited = self
            .claude_terminal
            .as_ref()
            .is_some_and(|state| state.terminal.read(cx).exited);
        let running = running && !exited;
        if running == self.cli_turn.is_some() {
            return;
        }
        self.cli_turn = running.then(monocode_core::sys::time::now_ms);
        cx.emit(SessionChanged);
        cx.notify();
    }

    /// Rebinds the tab to the session its running CLI moved to, so a restart
    /// resumes that conversation. One it leaves with messages keeps an entry.
    fn claude_terminal_bound(&mut self, session: &str, cx: &mut Context<Self>) {
        let running = self
            .claude_terminal
            .as_ref()
            .is_some_and(|state| !state.terminal.read(cx).exited);
        if !running || self.summary.provider_id.as_deref() == Some(session) {
            return;
        }
        // The fork a pending rewind resumes into is this same conversation.
        let forked = self
            .summary
            .provider_id
            .as_deref()
            .is_some_and(|bound| provider::claude_resume(bound).1.is_some());
        let moved = (|| {
            let left = match self.summary.has_messages && !forked {
                true => Some(self.claude_terminal_left(session)?),
                false => None,
            };
            locked(&self.store)?.provider_id(self.summary.id, session)?;
            Ok::<_, String>(left)
        })();
        match moved {
            Ok(left) => {
                self.summary.provider_id = Some(session.to_owned());
                if let Some(left) = left {
                    cx.emit(SessionLeft(left));
                }
                cx.emit(SessionChanged);
                cx.notify();
            }
            Err(error) => self.status = error,
        }
    }

    /// Gives the conversation this tab is leaving an entry of its own and
    /// returns it. An idle CLI entry that already lists `session` trades places
    /// with the tab, so nothing is listed twice; otherwise a new entry is made
    /// and the tab starts over, to be named from its next first message.
    fn claude_terminal_left(&mut self, session: &str) -> Result<Session, String> {
        let mut store = locked(&self.store)?;
        let id = self.summary.id;
        // Only CLI entries trade: they hold one row, a chat entry its transcript.
        let listed = store.sessions()?.into_iter().find(|other| {
            other.id != id
                && !other.archived
                && other.has_messages
                && other.provider_id.as_deref() == Some(session)
                && store
                    .agent_settings(other.id)
                    .ok()
                    .flatten()
                    .is_some_and(|settings| settings.terminal)
        });
        let mut left = match listed {
            Some(listed) => listed,
            None => {
                let created = store.create(&self.summary.provider, &self.summary.cwd)?;
                let mut settings = self.settings.clone();
                settings.model = self.model.clone();
                store.save_agent_settings(created.id, &settings)?;
                created
            }
        };
        let (mine, theirs) = (store.load(id)?.rows, store.load(left.id)?.rows);
        store.title(left.id, &self.summary.title)?;
        store.write_rows(left.id, 0, &mine)?;
        if let Some(leaving) = &self.summary.provider_id {
            store.provider_id(left.id, leaving)?;
        }
        store.title(id, &left.title)?;
        store.write_rows(id, 0, &theirs)?;
        drop(store);
        self.cancel_title_generation();
        let (title, has_messages) = (left.title.clone(), left.has_messages);
        left.title = std::mem::replace(&mut self.summary.title, title);
        left.has_messages = std::mem::replace(&mut self.summary.has_messages, has_messages);
        left.provider_id = self.summary.provider_id.clone();
        Ok(left)
    }

    /// This entry traded places with a tab whose CLI moved onto its
    /// conversation: it now lists the one that tab left.
    pub(crate) fn claude_terminal_traded(&mut self, summary: Session, cx: &mut Context<Self>) {
        self.cancel_title_generation();
        // A CLI of its own would still be on the conversation the tab took.
        self.claude_terminal = None;
        self.claude_start = None;
        self.summary.title = summary.title;
        self.summary.provider_id = summary.provider_id;
        self.summary.has_messages = summary.has_messages;
        cx.emit(SessionChanged);
        cx.notify();
    }

    /// The CLI has its first message: title the session and save one row, which
    /// is what lists it in the sidebar and in search after a restart.
    fn claude_terminal_named(&mut self, prompt: &str, cx: &mut Context<Self>) {
        if self.summary.has_messages {
            return;
        }
        self.generate_title(prompt, cx);
        let mut transcript = monocode_core::session::transcript::Transcript::default();
        transcript.begin("user");
        transcript.append(prompt);
        if let Err(error) = locked(&self.store)
            .and_then(|mut store| store.write_rows(self.summary.id, 0, &transcript.rows))
        {
            self.status = error;
        }
        self.summary.has_messages = true;
        self.summary.updated_at = monocode_core::sys::time::now_ms();
        cx.emit(SessionChanged);
        cx.notify();
    }
}
