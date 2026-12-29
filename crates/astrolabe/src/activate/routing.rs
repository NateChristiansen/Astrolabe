//! Provider hook inputs, command dispatch and activation transitions.
use super::context::{Activation, blocked, fresh, refused, switch_initiative, switch_on};
use super::proof::{session_shells, status};
use super::tickets::{leave, leave_with, print_command, reissue, ticket_text, write_json};
use super::{EFFORT_VAR, machine_on, now_ms, random_hex, read_state, state_dir, state_path};
use crate::hook::{self};
use crate::session::{Field, SessionState};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What a switch changes, done only after its result is ready to show.
pub(super) enum Change {
    Keep,
    Write(Box<SessionState>),
    /// The same binding, with only what the session was sent changed: no rebind, so a
    /// reload block stays and the nudge keeps its count.
    Record(Box<SessionState>),
    Remove,
}

pub(super) fn commit(dir: &Path, session: &str, change: &Change) -> Result<(), String> {
    let path = state_path(dir, session);
    if matches!(change, Change::Write(_) | Change::Remove) {
        let _ = std::fs::remove_file(fallback_block(dir, session));
    }
    match change {
        Change::Keep => Ok(()),
        Change::Write(state) | Change::Record(state) => write_json(&path, state),
        Change::Remove => {
            super::allow::cancel(dir, session)?;
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
        }
    }
}

/// `astrolabe activate <args>` for this session, run in its hook: what to show, and the
/// change to make once it's ready, with what to show instead if that fails.
pub(super) fn act(
    dir: &Path,
    args: &[&str],
    session: &str,
    (provider, seen_model, seen_effort): (&str, Option<&str>, Option<&str>),
    cwd: &Path,
    powershell: bool,
    key: &str,
) -> (String, bool, Change, String) {
    let previous = read_state(dir, session);
    match args {
        ["--status"] => (
            status(dir, session, powershell),
            true,
            Change::Keep,
            String::new(),
        ),
        ["--off"] => match previous {
            Ok(None) => (
                "This session has no effort set.".to_owned(),
                true,
                Change::Keep,
                String::new(),
            ),
            _ => (
                {
                    let gone = "This session has no effort or initiative now. The guard stays while Astrolabe is on for this machine.";
                    match previous
                        .ok()
                        .flatten()
                        .and_then(|p| super::leaving(&p, None, cwd))
                    {
                        Some(left) => format!("{gone}\n\n{left}"),
                        None => gone.to_owned(),
                    }
                },
                true,
                Change::Remove,
                "Astrolabe could NOT drop this session's effort, so it stays as it was".to_owned(),
            ),
        },
        ["--full"] => full(dir, previous, session, provider, cwd, powershell),
        ["--initiative", name] => {
            let previous = previous.ok().flatten();
            let refreshed = crate::record::refresh_notes();
            match switch_initiative(
                name,
                session,
                provider,
                cwd,
                previous.as_ref(),
                &[powershell],
            )
            .map(Activation::picked_up)
            .map(Activation::mid_session)
            .map(Activation::short)
            {
                Ok(activation) => {
                    let mut text = activation.text();
                    if let Some(left) = previous
                        .as_ref()
                        .and_then(|p| super::leaving(p, Some(&activation.state), cwd))
                    {
                        text = after_first_paragraph(&text, &left);
                    }
                    if let Some(note) = refreshed {
                        text = after_first_paragraph(&text, &note);
                    }
                    (
                        text,
                        true,
                        Change::Write(Box::new(activation.state)),
                        "Initiative binding could not be saved".into(),
                    )
                }
                Err(why) => (
                    format!("Initiative NOT loaded: {why}. The previous binding is unchanged."),
                    false,
                    Change::Keep,
                    String::new(),
                ),
            }
        }
        ["--initiative", _, "--worker"] => (
            "A worker cannot bind to an initiative.".into(),
            false,
            Change::Keep,
            String::new(),
        ),
        ["--effort", effort, rest @ ..] => {
            let Some(flags) = WorkerFlags::read(rest) else {
                return usage();
            };
            let previous = previous.ok().flatten();
            let seen_model = seen_model.map(str::trim).filter(|m| !m.is_empty());
            let seen_effort = seen_effort.map(str::trim).filter(|e| !e.is_empty());
            // Checked before anything is read or written: a refused worker binds nothing.
            let declared = match flags.worker {
                true => match flags.declared(seen_model, seen_effort) {
                    Ok(declared) => Some(declared),
                    Err(why) => {
                        return (
                            refused(effort, &why, previous.as_ref()),
                            false,
                            Change::Keep,
                            String::new(),
                        );
                    }
                },
                false => None,
            };
            // A worker reloading its effort without the flag is still that effort's worker.
            let worker = flags.worker
                || previous.as_ref().is_some_and(|p| {
                    p.worker.is_true()
                        && p.effort.as_deref().map(str::to_owned)
                            == effort.trim().parse::<u32>().ok().map(|n| n.to_string())
                });
            // The published checkpoint, not a stale local copy: another machine may hold it.
            let refreshed = crate::record::refresh_notes();
            match switch_on(
                dir,
                effort,
                session,
                provider,
                cwd,
                previous.as_ref(),
                &[powershell],
                worker,
            )
            .map(Activation::picked_up)
            .map(Activation::mid_session)
            .map(Activation::short)
            {
                Ok(mut activation) => {
                    let failed = refused(
                        effort,
                        "its state file couldn't be written",
                        previous.as_ref(),
                    );
                    if let Some((model, reasoning)) = &declared {
                        activation.state.model.set(model.clone());
                        activation.state.reasoning.set(reasoning.clone());
                    }
                    if let Some(seen) = seen_model {
                        activation.state.seen_model.set(seen.to_owned());
                    }
                    if worker {
                        // After the binding's own checks: a binding refused for another reason
                        // marks nothing active.
                        let delivered = activation
                            .state
                            .delivered
                            .as_deref()
                            .unwrap_or_default()
                            .to_owned();
                        let runs_on = declared
                            .as_ref()
                            .map(|(model, reasoning)| runs_on(model, reasoning, seen_model));
                        match crate::record::take_up(
                            effort,
                            &delivered,
                            key,
                            session,
                            provider,
                            cwd,
                            runs_on.as_deref(),
                        ) {
                            Ok((notice, hash)) => {
                                if let Some(hash) = hash {
                                    activation.state.delivered.set(hash);
                                }
                                if !notice.is_empty() {
                                    activation.head += &format!("\n\n{notice}");
                                }
                            }
                            Err(why) => {
                                return (
                                    refused(effort, &why, previous.as_ref()),
                                    false,
                                    Change::Keep,
                                    String::new(),
                                );
                            }
                        }
                    }
                    let mut text = activation.text();
                    // Ahead of anything about the folder: it's the one thing to do first.
                    if let Some(left) = previous
                        .as_ref()
                        .and_then(|p| super::leaving(p, Some(&activation.state), cwd))
                    {
                        text = after_first_paragraph(&text, &left);
                    }
                    if let Some(note) = refreshed {
                        text = after_first_paragraph(&text, &note);
                    }
                    (
                        text,
                        true,
                        Change::Write(Box::new(activation.state)),
                        failed,
                    )
                }
                Err(why) => (
                    refused(effort, &why, previous.as_ref()),
                    false,
                    Change::Keep,
                    String::new(),
                ),
            }
        }
        _ => usage(),
    }
}

/// `activate --full`: the bound record's whole text, as a session start gives it with the
/// owner's note and the guard's scope, for a session that no longer has what a short form
/// left out. Nothing but the record of what was sent changes.
fn full(
    dir: &Path,
    previous: Result<Option<SessionState>, String>,
    session: &str,
    provider: &str,
    cwd: &Path,
    powershell: bool,
) -> (String, bool, Change, String) {
    let state = match previous {
        Ok(Some(state)) if state.bound_key().is_some() => state,
        Ok(_) => {
            return (
                "This session has no effort or initiative loaded, so there's no text to print. Load one with `astrolabe activate --effort <n>` or `--initiative <slug>`.".to_owned(),
                false,
                Change::Keep,
                String::new(),
            );
        }
        Err(why) => {
            return (
                format!("This session's state can't be read ({why}), so there's no text to print."),
                false,
                Change::Keep,
                String::new(),
            );
        }
    };
    let key = state.bound_key().unwrap_or_default().to_owned();
    let refreshed = crate::record::refresh_notes();
    let built = match state.initiative_key() {
        Some(_) => switch_initiative(&key, session, provider, cwd, Some(&state), &[powershell]),
        None => switch_on(
            dir,
            &key,
            session,
            provider,
            cwd,
            Some(&state),
            &[powershell],
            false,
        ),
    };
    match built.map(Activation::full) {
        Ok(activation) => {
            let mut text = activation.text();
            if let Some(note) = refreshed {
                text = after_first_paragraph(&text, &note);
            }
            let mut kept = state;
            kept.sent = activation.state.sent;
            (
                text,
                true,
                Change::Record(Box::new(kept)),
                "Astrolabe printed the whole text but couldn't record it, so the next rebind sends it whole again".to_owned(),
            )
        }
        Err(why) => (
            format!("The whole text couldn't be built: {why}. The binding is unchanged."),
            false,
            Change::Keep,
            String::new(),
        ),
    }
}

fn usage() -> (String, bool, Change, String) {
    ("Usage: astrolabe activate <--effort <n> [--worker --model <model> --reasoning <effort>]|--initiative <slug or title>|--full|--status|--off>, run alone so the hook can bind it.".to_owned(), false, Change::Keep, String::new())
}

/// What a worker binding declares after `--effort <n>`: `--worker`, and the model and
/// reasoning effort its dispatcher launched it with. Only a worker declares them.
struct WorkerFlags<'a> {
    worker: bool,
    model: Option<&'a str>,
    reasoning: Option<&'a str>,
}

/// Why a worker binding is refused without its model and effort. Neutral text: the
/// defaults by provider live in each provider's guide, linked from docs/hosts.md.
const UNDECLARED: &str = "a worker binds with the model and reasoning effort it was launched with, as in `astrolabe activate --effort <n> --worker --model <model> --reasoning <effort>`, because a launch that names neither inherits the host's defaults, which can be its costliest model at a high effort. The dispatcher's brief names both: by default the model its provider guide names, at medium effort, and a higher one only with the reason in the brief. If the brief names neither, ask the dispatcher, and do no work until it answers";

impl<'a> WorkerFlags<'a> {
    fn read(rest: &[&'a str]) -> Option<Self> {
        let mut flags = Self {
            worker: false,
            model: None,
            reasoning: None,
        };
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match *word {
                "--worker" => flags.worker = true,
                "--model" => flags.model = Some(words.next()?),
                "--reasoning" => flags.reasoning = Some(words.next()?),
                _ => return None,
            }
        }
        let declares = flags.model.is_some() || flags.reasoning.is_some();
        (flags.worker || !declares).then_some(flags)
    }

    /// Both named, and neither plainly another than what the host's hook input says this
    /// session runs on: Codex names the model, Claude the effort level. An alias such as
    /// `opus` matches the full id it stands for.
    fn declared(
        &self,
        seen: Option<&str>,
        seen_effort: Option<&str>,
    ) -> Result<(String, String), String> {
        let named = |value: Option<&'a str>| {
            value
                .map(str::trim)
                .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))
        };
        let (Some(model), Some(reasoning)) = (named(self.model), named(self.reasoning)) else {
            return Err(UNDECLARED.to_owned());
        };
        if let Some(seen) = seen
            && !same_model(model, seen)
        {
            return Err(format!(
                "this session runs on {seen}, not the declared {model}. A worker runs on the model its dispatcher chose, so the dispatcher stops this session and launches it again with that model, or corrects the declaration if {seen} is the one it meant"
            ));
        }
        if let Some(level) = seen_effort
            && !level.eq_ignore_ascii_case(reasoning)
        {
            return Err(format!(
                "this session runs at {level} effort, not the declared {reasoning}. A worker runs at the effort its dispatcher chose, so the dispatcher stops this session and launches it again at that effort, or corrects the declaration if {level} is the one it meant"
            ));
        }
        Ok((model.to_owned(), reasoning.to_owned()))
    }
}

fn same_model(declared: &str, seen: &str) -> bool {
    let (declared, seen) = (declared.to_ascii_lowercase(), seen.to_ascii_lowercase());
    seen.contains(&declared) || declared.contains(&seen)
}

/// The effort note's `runs_on`: the declared model and effort, and the host's own name for
/// the model when it gave one that differs only as an alias does.
fn runs_on(model: &str, reasoning: &str, seen: Option<&str>) -> String {
    match seen.filter(|s| !s.eq_ignore_ascii_case(model)) {
        Some(seen) => format!("{model} ({seen}), {reasoning} effort"),
        None => format!("{model}, {reasoning} effort"),
    }
}

/// A refresh note after the opening paragraph, never before it: that paragraph begins
/// "Astrolabe is on", the line a pickup checks before trusting the rest.
pub(super) fn after_first_paragraph(text: &str, note: &str) -> String {
    match text.split_once("\n\n") {
        Some((first, rest)) => format!("{first}\n\n{note}\n\n{rest}"),
        None => format!("{text}\n\n{note}"),
    }
}

/// The shell tools a pre-command hook is sent for: Claude's two, and Codex's names for its
/// shell commands. Their input must carry the command.
pub(super) const SHELL_TOOLS: [&str; 6] = [
    "bash",
    "powershell",
    "shell",
    "shell_command",
    "exec_command",
    "local_shell",
];

/// Why a pre-command hook's input can't be read, if it can't: not a JSON object (empty,
/// truncated, or anything else), no tool named, a shell tool with no command, or a command
/// the guard would read that isn't text or a list of text. The command is looked for in the
/// field the guard judges, so the two can't disagree. Input for a tool the guard doesn't
/// check is readable and passes as before.
pub(super) fn unreadable(input: &Value) -> Option<&'static str> {
    if !input.is_object() {
        return Some("not a JSON object");
    }
    let Some(tool) = input["tool_name"].as_str().filter(|t| !t.is_empty()) else {
        return Some("no tool named");
    };
    if crate::guard::not_a_shell(tool) {
        return None;
    }
    let shell = is_shell_tool(tool);
    match crate::guard::command_field(&input["tool_input"]) {
        None if shell => Some("no command for its shell tool"),
        Some(command) if !crate::guard::readable_command(command) => {
            Some("a command that isn't text or a list of text")
        }
        _ => None,
    }
}

pub(super) fn is_shell_tool(tool: &str) -> bool {
    SHELL_TOOLS.iter().any(|s| tool.eq_ignore_ascii_case(s))
}

/// The tool an input names, read from its text when it was too big to parse whole: the first
/// `"tool_name": "<name>"`, as the apps put it ahead of the tool's input.
pub(super) fn tool_named_in(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(1 << 16)]);
    let rest = text.split_once("\"tool_name\"")?.1.trim_start();
    let rest = rest.strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let (name, _) = rest.split_once('"')?;
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
    (!name.is_empty() && plain).then(|| name.to_owned())
}

/// Set by whatever starts a session that may only read and answer, such as an unattended plan
/// made from text somebody else wrote.
pub const READ_ONLY_VAR: &str = "AGENT_READ_ONLY";

const READ_ONLY: &str = "This session was started to read and answer only (AGENT_READ_ONLY), so Astrolabe records nothing for it. Leave the notes as they are and put what matters in your answer.";

/// Anything but empty or `0` counts, so a launcher that writes `true` isn't ignored.
fn read_only() -> bool {
    std::env::var_os(READ_ONLY_VAR).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Whether a shell command runs this program anywhere in it.
fn own_command(input: &Value) -> bool {
    !crate::guard::not_a_shell(input["tool_name"].as_str().unwrap_or_default())
        && crate::guard::command_field(&input["tool_input"]).is_some_and(|command| {
            crate::effort::command::simple_commands(&crate::guard::command_text(command))
                .iter()
                .any(|words| crate::effort::command::astrolabe_args(words).is_some())
        })
}

/// `astrolabe hook <event> --if-active`. Silent in a session that's off, except for its own
/// switch. Always exits 0, like the hooks it reuses.
pub fn gate(event: &str) {
    std::panic::set_hook(Box::new(|_| {}));
    // Off for the machine: nothing at all, as if the plugin weren't there. The input is
    // still read, so the app's write to the hook ends as it always has.
    if !state_dir().is_some_and(|dir| machine_on(&dir)) {
        hook::read_stdin(crate::deadline::read_time(event));
        return;
    }
    // From here the event answers inside its own time, whatever holds it up.
    crate::deadline::start(event);
    if std::panic::catch_unwind(|| answer(event)).is_err() {
        crate::deadline::failed();
    }
    crate::deadline::done();
}

fn answer(event: &str) {
    let (bytes, over) = hook::read_stdin(crate::deadline::read_time(event));
    crate::deadline::stall("read");
    if std::env::var_os("ASTROLABE_HOOK_TEST_PANIC").is_some() {
        panic!("test");
    }
    let input: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let session = input["session_id"].as_str().filter(|s| !s.is_empty());
    // A child agent shares its parent's session id. It gets the guard, as every session does
    // while the machine is on, but no context or authority, can't switch, and doesn't count
    // toward the parent's proof.
    let child = input["agent_id"].as_str().is_some_and(|a| !a.is_empty());
    let read_only = read_only();
    match event {
        "session-start" if read_only => {
            if !child && let Some(text) = super::context::read_only(&input) {
                hook::say(&json!({"hookSpecificOutput": {
                    "hookEventName": "SessionStart", "additionalContext": text,
                }}));
            }
        }
        // Its other events only name, mark or save, which is what it was started without.
        _ if read_only && event != "pre-command" => {}
        "pre-command" => {
            // Too big to read whole: a tool the guard doesn't check still runs, as it would
            // have; anything else can't be checked.
            let named = over.then(|| tool_named_in(&bytes)).flatten();
            if named
                .as_deref()
                .is_some_and(|t| !is_shell_tool(t) && !crate::guard::launch_tool(t))
            {
                return;
            }
            // Not recorded as a denial, so it counts toward no session's proof.
            let what = match over {
                true => {
                    Some("more than the hook reads whole, for a shell tool or one it couldn't name")
                }
                false => unreadable(&input),
            };
            if let Some(what) = what {
                return hook::say(&hook::deny(&format!(
                    "Astrolabe couldn't read what the app sent its hook ({what}), so it can't tell which session this is or check the command, and it blocks the command rather than let it run unguarded. If this keeps happening, the app's hook input has changed or the plugin is broken; the owner can run `astrolabe off` in a terminal to stop Astrolabe on this machine until it's fixed."
                )));
            }
            // The guard alone: a command of this program's would do its write here, in the
            // hook, before anything else that refuses the command has its say.
            if read_only {
                return match own_command(&input) {
                    true => hook::say(&hook::deny(READ_ONLY)),
                    false => hook::guard(&bytes, state_dir().as_deref()),
                };
            }
            let answer = std::panic::catch_unwind(|| switch_command(&input, session, child));
            if let Ok(Some(answer)) = answer {
                // A write is answered when this hook's own answer goes out with its result:
                // it's marked so as the answer is printed, and its intent removed after. If
                // the backstop answered first, the session was denied: the backstop marked
                // the intent unanswered, it stays with its reply, and the session's retry
                // is given that reply instead of writing again.
                if hook::said(&answer, crate::record::mark_answered) {
                    crate::record::answered();
                }
                return;
            }
            // A commit is work the save should cover; a child's counts for its parent.
            let tool = input["tool_name"].as_str().unwrap_or_default();
            let shell = crate::guard::command_field(&input["tool_input"])
                .filter(|_| !crate::guard::not_a_shell(tool));
            if let (Some(session), Some(command)) = (session, shell)
                && crate::nudge::commits(&crate::guard::command_text(command))
            {
                let _ = std::panic::catch_unwind(|| crate::nudge::mark(session, false));
            }
            // The plugin's denials go in its state folder, which every app reads the same.
            let dir = state_dir();
            let guard = || hook::guard(&bytes, dir.as_deref());
            let (Some(session), Some(dir)) = (session, dir.as_deref()) else {
                return guard();
            };
            match read_state(dir, session) {
                Ok(None) => guard(),
                Ok(Some(state)) => match block_reason(dir, &state, session) {
                    Some(why) => hook::say(&hook::deny(&blocked(
                        state.record_kind(),
                        state.bound_key().unwrap_or_default(),
                        &why,
                        None,
                    ))),
                    None => {
                        // The verdict first, printed last as before: the owner-reply check
                        // can be slow, and its time must not cost a verdict already reached.
                        let verdict = hook::verdict(&bytes, Some(dir));
                        if !child {
                            let _ =
                                std::panic::catch_unwind(|| crate::reply::check(&input, session));
                        }
                        // Any shell command may change files: the repo as it is before one
                        // that will run, so the turn end can tell this session's changes.
                        if shell.is_some() && verdict.is_none() {
                            let folder = hook::folder(&input);
                            let background = input["tool_input"]["run_in_background"] == true;
                            let _ = std::panic::catch_unwind(|| {
                                crate::nudge::before_shell(
                                    dir,
                                    session,
                                    folder.as_deref(),
                                    background,
                                )
                            });
                        }
                        if let Some(denial) = verdict {
                            hook::say(&denial);
                        }
                    }
                },
                Err(why) => hook::say(&hook::deny(&format!(
                    "Astrolabe is on for this session but can't read its state ({why}), so it can't judge this command. Repair: run `astrolabe activate --off` (the guard keeps running), then load the effort again."
                ))),
            }
        }
        "post-tool" => {
            let tool = input["tool_name"].as_str().unwrap_or_default();
            if let (Some(session), true) = (session, crate::nudge::EDIT_TOOLS.contains(&tool)) {
                let plan = crate::nudge::plan_edit(&input);
                let _ = std::panic::catch_unwind(|| crate::nudge::mark(session, plan));
            }
        }
        "stop" if !child => {
            if let Some(session) = session {
                let _ = std::panic::catch_unwind(|| crate::reply::check(&input, session));
            }
            let answer = std::panic::catch_unwind(|| crate::nudge::at_stop(&input, session?));
            if let Ok(Some(answer)) = answer {
                hook::say(&answer);
            }
        }
        "session-end" if !child => {
            if let Some(session) = session {
                let _ = std::panic::catch_unwind(|| crate::nudge::at_end(session));
            }
        }
        "session-start" if !child => {
            // Anything an earlier session left unpublished goes now, in the background.
            let _ = std::panic::catch_unwind(crate::nudge::push_pending);
            // And the home is up, so the owner's board is there before they look.
            let _ = std::panic::catch_unwind(|| {
                if let Ok((_, notes)) = crate::record::notes_here() {
                    crate::home::ensure_serving(&notes);
                }
            });
            let text = std::panic::catch_unwind(|| session_start(&input, session?));
            // After the reload, so the name is the effort's as it stands now.
            let name = std::panic::catch_unwind(|| naming(&input, session?, true))
                .ok()
                .flatten();
            let mut inner = json!({"hookEventName": "SessionStart"});
            if let Ok(Some(text)) = text {
                inner["additionalContext"] = text.into();
            }
            if let Some(name) = name {
                inner["sessionTitle"] = name.into();
            }
            if inner.as_object().is_some_and(|o| o.len() > 1) {
                hook::say(&json!({ "hookSpecificOutput": inner }));
            }
        }
        // Each prompt, for a session that picked an effort up since the last one: no hook
        // before a command can name a session, so this is the soonest after a mid-session bind.
        "prompt" if !child => {
            if let Ok(Some(name)) = std::panic::catch_unwind(|| naming(&input, session?, false)) {
                let inner = json!({"hookEventName": "UserPromptSubmit", "sessionTitle": name});
                hook::say(&json!({ "hookSpecificOutput": inner }));
            }
        }
        _ => {}
    }
}

/// The name to give a Claude session now, if any, recorded as given. Only the effort's name,
/// once per change of it, and never over a rename the owner made after Astrolabe's: the app
/// tells the hook the session's current custom name. Before Astrolabe has named a session it
/// can't tell the owner's name from the desktop app's own, so binding an effort wins then.
/// Codex hooks can't name a thread; its agent is told to (see `mid_session`).
pub(super) fn naming(input: &Value, session: &str, at_start: bool) -> Option<String> {
    if provider(input) != "claude" {
        return None;
    }
    // Claude takes a session-start name only for these; a later prompt names the rest.
    let source = input["source"].as_str();
    if at_start && source.is_some_and(|s| !["startup", "resume", "fork"].contains(&s)) {
        return None;
    }
    let dir = state_dir()?;
    let mut state = read_state(&dir, session).ok().flatten()?;
    if state.provider.as_deref().is_some_and(|p| p != "claude") {
        return None;
    }
    let name = state.name.as_deref()?.to_owned();
    let named = state.named.as_deref();
    if named == Some(name.as_str()) {
        return None;
    }
    let current = input["session_title"].as_str().filter(|t| !t.is_empty());
    // Called that already, by its agent with the app's own tool: recorded, nothing to give.
    let already = current == Some(name.as_str());
    // A name that's none of Astrolabe's, after it named the session or told the agent to:
    // the owner's. Still Astrolabe's earlier name, the agent had no tool, so the hook gives it.
    let told = state.told.as_deref() == Some(name.as_str());
    let owners = current.is_some_and(|c| !already && Some(c) != named && (named.is_some() || told));
    if owners {
        return None;
    }
    state.named.set(name.clone());
    // Unrecorded, a name given now would read as the owner's next time.
    write_json(&state_path(&dir, session), &state).ok()?;
    (!already).then_some(name)
}

pub(crate) fn provider(input: &Value) -> &'static str {
    // Codex adds a turn id to tool hooks and names its transcripts `rollout-…`; Claude does neither.
    let transcript = input["transcript_path"].as_str().unwrap_or_default();
    let name = Path::new(transcript).file_name().and_then(|n| n.to_str());
    let codex = input.get("turn_id").is_some() || name.is_some_and(|n| n.starts_with("rollout-"));
    if codex { "codex" } else { "claude" }
}

/// The hook's answer to `astrolabe activate …`: done here, for this session, and the command
/// rewritten to print it. Only a plain command is taken, so it's exactly what the hook read.
pub(super) fn switch_command(input: &Value, session: Option<&str>, child: bool) -> Option<Value> {
    // A patch that quotes one of these commands is an edit, not a command (lesson, 2026-11-06).
    if crate::guard::not_a_shell(input["tool_name"].as_str().unwrap_or_default()) {
        return None;
    }
    if let Some(answer) = super::housekeeping::command(input, session, child) {
        return Some(answer);
    }
    let tool_input = &input["tool_input"];
    let key = crate::guard::command_key(tool_input);
    let command = tool_input[key].as_str()?.trim();
    // What each simple command of the line that runs astrolabe is given, read the way the
    // effort and notes commands are found: wherever it sits in a chain, behind an
    // assignment or `time`, by name, `.exe` name or path, with its words quoted or not. One
    // answer in the hook to whether a command is astrolabe's.
    let runs: Vec<Vec<String>> = (crate::effort::command::simple_commands(command).iter())
        .filter_map(|words| crate::effort::command::astrolabe_args(words))
        .map(<[String]>::to_vec)
        .collect();
    let runs_verb = |verb: &str| (runs.iter()).any(|args| args.first().is_some_and(|v| v == verb));
    if runs_verb("on") || runs_verb("off") {
        return Some(hook::deny(
            "The machine switch is the owner's: they run `astrolabe on` or `astrolabe off` in a terminal, because it changes every session. To drop this session's effort, run `astrolabe activate --off`.",
        ));
    }
    if runs_verb("allow") {
        if child {
            return Some(hook::deny(
                "A subagent can't record an owner approval; report to the parent session.",
            ));
        }
        let Some(session) = session else {
            return Some(hook::deny(
                "No approval recorded: the hook didn't name a session.",
            ));
        };
        let powershell = super::proof::powershell_input(input);
        let result = state_dir()
            .ok_or_else(|| "no state folder".to_owned())
            .and_then(|dir| {
                if let Ok(Some(state)) = read_state(&dir, session)
                    && let Some(why) = block_reason(&dir, &state, session)
                {
                    return Err(why);
                }
                // As with activation, prepare a readable result before committing a change.
                let ticket = leave(&dir, super::allow::SUCCESS, true)?;
                if let Err(why) = super::allow::mint(&dir, input, command, session, powershell) {
                    reissue(&dir, &ticket, &format!("Approval refused: {why}."))?;
                }
                Ok(ticket)
            });
        return Some(match result {
            Ok(ticket) => rewrite_to_show(tool_input, key, &ticket, powershell, true),
            Err(why) => hook::deny(&format!(
                "Astrolabe couldn't record or show the approval: {why}."
            )),
        });
    }
    // An effort command is done here, in the hook, bound to the session the app named, and
    // the app runs only a print of the result (see `record`).
    if crate::effort::EffortCommand::is_effort_command(command) {
        let session = session?;
        if child {
            return Some(hook::deny(
                "A subagent can't create or save an effort: one session writes an effort's record, the one the owner talks to. Report to it instead.",
            ));
        }
        // A worker was dispatched to its effort by another agent: it saves that effort's own
        // record, and nothing else, because the dispatcher files the efforts, reviews and
        // closes them, and writes the one journal line a day for the lot: last night's
        // thirteen lane lines were read by no one (owner, 2026-11-04 and 2026-11-07).
        let worker = state_dir()
            .and_then(|dir| read_state(&dir, session).ok().flatten())
            .filter(|state| state.worker.is_true())
            .map(|state| state.effort.as_deref().unwrap_or_default().to_owned());
        let powershell = super::proof::powershell_input(input);
        let cwd = hook::folder(input).unwrap_or_else(|| ".".into());
        let (text, ok, digest, op_key) = match crate::effort::EffortCommand::parse_in(
            command, powershell,
        ) {
            Ok(parsed)
                if worker.is_some()
                    && (parsed.verb != "read"
                        && (parsed.verb != "save"
                            || parsed.flag("journal").is_some()
                            || parsed.flag("effort").is_some())) =>
            {
                return Some(hook::deny(&format!(
                    "This session is a worker under effort {}: it saves that effort's state, decisions and pieces, and nothing else; the session that dispatched it files efforts, writes the day's journal line and marks the others. Report to it instead.",
                    worker.unwrap_or_default()
                )));
            }
            Ok(parsed) => {
                // The same tool call retried gets the same key, so it can't commit twice.
                let op_key = match input["tool_use_id"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => crate::notes::hash(&format!("{session} {id} {}", parsed.digest())),
                    None => random_hex().unwrap_or_else(|_| parsed.digest()),
                };
                let done = match parsed.verb.as_str() {
                    "new" => crate::record::new(
                        &parsed,
                        &op_key,
                        session,
                        provider(input),
                        &cwd,
                        &[powershell],
                    ),
                    "read" => crate::record::read(&parsed, session, &cwd),
                    "journal" => crate::record::journal(&parsed, &op_key, session, &cwd),
                    "initiative" => {
                        crate::record::initiative(&parsed, &op_key, session, provider(input), &cwd)
                    }
                    _ => crate::record::save(&parsed, &op_key, session, provider(input), &cwd),
                };
                (done.text, done.ok, Some(parsed.digest()), Some(op_key))
            }
            Err(why) => {
                let (text, ok) = crate::effort::refusal(command, powershell, &why);
                (text, ok, None, None)
            }
        };
        crate::deadline::stall("ticket");
        let left = state_dir()
            .ok_or_else(|| "no home folder".to_owned())
            .and_then(|dir| leave_with(&dir, &text, ok, digest.as_deref(), Some(&cwd)));
        return Some(match left {
            Ok(ticket) => {
                // The ticket holds the result, but the session has it only once this hook's
                // answer goes out, so the intent that held it goes then (see `answer`). A
                // failed one keeps its intent, which is its recovery plan.
                if let (Some(op_key), true) = (op_key, ok) {
                    crate::record::answers(&op_key);
                }
                rewrite_to_show(
                    tool_input,
                    key,
                    &ticket,
                    powershell,
                    ok || crate::record::landed(&text),
                )
            }
            Err(why) => hook::deny(&format!(
                "Astrolabe couldn't show this effort command's result ({why}); run `astrolabe notes status`."
            )),
        });
    }
    if !runs_verb("activate") {
        return None;
    }
    // Only a plain command is taken as the switch, so it's exactly what the hook read:
    // astrolabe first, then words the strict reader accepts. One with shell around it
    // isn't rewritten: it runs bare, and the program refuses it and says to run it alone.
    let plain = || {
        let mut parser = crate::effort::command::Words::new(command);
        let program = parser.program().ok()??;
        let mut owned = vec![program];
        while let Some(word) = parser.next_word().ok()? {
            owned.push(word);
        }
        let taken = crate::effort::command::is_astrolabe(&owned[0])
            && owned.get(1).is_some_and(|verb| verb == "activate");
        taken.then_some(owned)
    };
    let owned = plain()?;
    let words: Vec<&str> = owned.iter().map(String::as_str).collect();
    if words.contains(&"--show") {
        return Some(hook::deny(
            "Astrolabe's tickets come only from its hook, so a typed one is refused. Run the command without --show.",
        ));
    }
    if child {
        return Some(hook::deny(
            "A subagent can't switch Astrolabe on or off: the switch is the parent session's. A subagent of a switched-on session gets the guard only.",
        ));
    }
    let session = session?;
    let cwd = hook::folder(input).unwrap_or_else(|| ".".into());
    let powershell = super::proof::powershell_input(input);
    let left = state_dir()
        .ok_or_else(|| "no home folder".to_owned())
        .and_then(|dir| {
            let (text, ok, change, failed) = act(
                &dir,
                &words[2..],
                session,
                // The app, and the model its hook input says this session runs on.
                // Claude sends the effort as `effort.level`; a bare string is read too.
                (
                    provider(input),
                    input["model"].as_str(),
                    input["effort"]["level"]
                        .as_str()
                        .or(input["effort"].as_str()),
                ),
                &cwd,
                powershell,
                // The same tool call retried gets the same key; with no id, every call its own.
                &match input["tool_use_id"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => crate::notes::hash(&format!("{session} {id} {command}")),
                    None => random_hex().unwrap_or_else(|_| {
                        crate::notes::hash(&format!(
                            "{session} {command} {}",
                            crate::notes::now_ms()
                        ))
                    }),
                },
            );
            // The result first: a switch whose result can't be shown isn't made.
            let ticket = leave(&dir, &text, ok)?;
            if let Err(why) = commit(&dir, session, &change) {
                let text = format!("{failed}: {why}.");
                reissue(&dir, &ticket, &text).map_err(|_| text.clone())?;
            }
            // A rebind or switch-off starts the nudge's count afresh: a print an interrupted
            // turn left would count other sessions' work since, and a take-up's own commit in
            // the notes checkout moves what it compares. A reload at session start, which a
            // compaction mid-turn also sends, keeps it.
            if matches!(change, Change::Write(_) | Change::Remove) {
                crate::nudge::clear_shell(session);
            }
            Ok(ticket)
        });
    Some(match left {
        Ok(ticket) => rewrite_to_show(tool_input, key, &ticket, powershell, true),
        Err(why) => hook::deny(&format!(
            "Astrolabe couldn't finish this ({why}). Run `astrolabe activate --status` to see where this session stands; claim no new protection."
        )),
    })
}

/// The command the app runs instead: a plain read of the ticket's text. A read-only command
/// runs in every mode, where Claude's plan mode ignores a hook's allow for anything else
/// and its classifier denied this program's own print; the hook has written by then, so a
/// denied print would hide a write that happened. This program's `--show` is the fallback
/// when there's no state folder to name. Effort and notes commands pass whether they worked,
/// and in a POSIX shell a failed one's read fails too (see `print_command`); activation and
/// approvals keep the read's own status.
pub(super) fn rewrite_to_show(
    tool_input: &Value,
    key: &str,
    ticket: &str,
    powershell: bool,
    worked: bool,
) -> Value {
    let text = state_dir().map(|dir| ticket_text(&dir.join("shown"), ticket));
    let text = text.map(|p| p.display().to_string());
    let print = match text {
        Some(path) => print_command(&path, powershell, worked),
        None => {
            // This program by its full path: a login shell's PATH can find another copy.
            let exe = std::env::current_exe().map(|exe| exe.display().to_string());
            let exe = exe.ok().filter(|exe| !exe.contains('\''));
            let exe = exe.map_or("astrolabe".to_owned(), |exe| format!("'{exe}'"));
            // PowerShell reads a quoted path followed by arguments as an error, so call it.
            let call = if powershell { "& " } else { "" };
            format!("{call}{exe} activate --show {ticket}")
        }
    };
    let mut updated = tool_input.clone();
    updated[key] = print.into();
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": updated,
    }})
}

/// Where a failed reload's block goes when the state file can't take it: the temp folder.
/// Named for the state folder too, as another folder's sessions are another switch.
pub(super) fn fallback_block(dir: &Path, session: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let folder = Sha256::digest(dir.display().to_string());
    let folder: String = folder.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name = state_path(Path::new(""), session);
    std::env::temp_dir().join(format!("astrolabe-blocked-{folder}-{}", name.display()))
}

/// Why this session's shell commands are blocked, if a reload failed.
pub(crate) fn block_reason(dir: &Path, state: &SessionState, session: &str) -> Option<String> {
    if let Some(why) = state.reload_failed.as_deref() {
        return Some(why.to_owned());
    }
    let bytes = std::fs::read(fallback_block(dir, session)).ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    (body["effort"].as_str() == state.bound_key())
        .then(|| body["why"].as_str().unwrap_or("unknown").to_owned())
}

/// A resumed session keeps its switch with fresh context; a launch may switch on by
/// `ASTROLABE_EFFORT`; any other session stays silent.
pub(super) fn session_start(input: &Value, session: &str) -> Option<String> {
    let cwd = input["cwd"].as_str().map(PathBuf::from);
    let cwd = cwd.or_else(|| std::env::current_dir().ok())?;
    let launched = std::env::var(EFFORT_VAR)
        .ok()
        .filter(|e| !e.trim().is_empty());
    let Some(dir) = state_dir() else {
        return launched.map(|e| refused(&e, "no home folder for its state", None));
    };
    let mut state = read_state(&dir, session);
    // What the session holds after a start, a compaction's included, isn't known, so the
    // record of what it was sent goes first, before anything slow: a reload that fails or
    // runs out of time leaves the next rebind, the repair, to send everything.
    if let Ok(Some(held)) = &mut state
        && !held.sent.is_missing()
    {
        held.sent = Field::Missing;
        let _ = write_json(&state_path(&dir, session), held);
    }
    // Another machine may have saved since: the published checkpoint, not a stale copy. The
    // refresh may renumber this session's effort, so the state is read again after it.
    let refreshed = match &state {
        Ok(Some(_)) => crate::record::refresh_notes(),
        _ => None,
    };
    let state = match state {
        Ok(Some(_)) => read_state(&dir, session),
        other => other,
    };
    match state {
        Ok(Some(state)) => {
            let effort = state.bound_key().unwrap_or_default().to_owned();
            let provider = state.provider.as_deref().unwrap_or("claude").to_owned();
            // No tool at session start: the provider's usual shell.
            let shells = session_shells(&provider);
            Some(
                match if state.initiative_key().is_some() {
                    switch_initiative(&effort, session, &provider, &cwd, Some(&state), &shells)
                } else {
                    switch_on(
                        &dir,
                        &effort,
                        session,
                        &provider,
                        &cwd,
                        Some(&state),
                        &shells,
                        false,
                    )
                } {
                    Ok(mut activation) => {
                        // What the session holds after a start, a compaction's included,
                        // isn't known: the next rebind or filing sends everything again.
                        activation.state.sent = Field::Missing;
                        match commit(
                            &dir,
                            session,
                            &Change::Write(Box::new(activation.state.clone())),
                        ) {
                            // The note is fitted with the rest, so it can't push the text over.
                            Ok(()) => activation.fitted_after(refreshed.as_deref()),
                            Err(why) => format!(
                                "Astrolabe stays on for {}, guard included, but couldn't save its reload: {why}. Tell the owner.",
                                state.record_label()
                            ),
                        }
                    }
                    // The hook's time for reading repos is gone, so a repo not read proves
                    // nothing about it: the session keeps its effort and guard, is told
                    // the hook was slow, and nothing is blocked for someone to repair.
                    Err(_) if crate::deadline::reading_time_is_up() => {
                        crate::deadline::START_OUT_OF_TIME.to_owned()
                    }
                    Err(why) => {
                        // Context failed, protection mustn't: stay on, and block until repaired.
                        let mut state = state.clone();
                        state.reload_failed.set(why.clone());
                        let saved = write_json(&state_path(&dir, session), &state);
                        let body = json!({"effort": effort, "why": why, "at_ms": now_ms()});
                        match saved.or_else(|e| {
                            write_json(&fallback_block(&dir, session), &body)
                                .map_err(|f| format!("{e}; {f}"))
                        }) {
                            Ok(()) => blocked(
                                state.record_kind(),
                                state.bound_key().unwrap_or_default(),
                                &why,
                                None,
                            ),
                            Err(e) => blocked(state.record_kind(), &effort, &why, Some(&e)),
                        }
                    }
                },
            )
        }
        Ok(None) => {
            let Some(effort) = launched else {
                return Some(fresh(&cwd, provider(input)));
            };
            let shells = session_shells(provider(input));
            Some(
                match switch_on(
                    &dir,
                    &effort,
                    session,
                    provider(input),
                    &cwd,
                    None,
                    &shells,
                    false,
                ) {
                    Ok(activation) => {
                        match write_json(&state_path(&dir, session), &activation.state) {
                            Ok(()) => activation.fitted(),
                            Err(why) => refused(
                                &effort,
                                &format!("its state file couldn't be written: {why}"),
                                None,
                            ),
                        }
                    }
                    Err(why) => refused(&effort, &format!("{why} (from {EFFORT_VAR})"), None),
                },
            )
        }
        Err(why) => Some(format!(
            "Astrolabe state for this session can't be read ({why}). Shell commands are blocked until it's repaired: run `astrolabe activate --off` (the guard keeps running), then load the effort again."
        )),
    }
}
