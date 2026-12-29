//! Effort loading and the text delivered to a session.
use super::proof::{session_token, steps_unless_proven};
use super::repos::{
    Repos, common_dir, folder_remotes, in_notes, linear_team, normalize_remote, notes_and_repos,
    repo_names, session_repo,
};
use super::routing::after_first_paragraph;
use super::{now_ms, state_dir};
use crate::effort::frontmatter;
use crate::effort::{AUTHORITIES, DEFAULT_INVOLVEMENT, INVOLVEMENTS};
use crate::hook::comparable;
use crate::registry::AGENT;
use crate::session::{Binding, Field, SessionState};
use serde_json::Value;
use std::path::Path;

/// A hook's text is cut at 10,000 characters by Claude Code and near 2,500 tokens by Codex
/// (docs/hosts.md). This is under both, in the unit `counted` gives each. Which notes go
/// inline is still chosen against it, so a session that fit before gets the same text.
pub(super) const HOOK_LIMIT: usize = 9800;

/// What the text as sent may come to, in the unit `counted` gives the app. Claude Code took
/// exactly 10,000 UTF-16 units whole at a launch, a compaction and a resume (effort 404's
/// probes, 2026-11-19 and 20). Codex's cut isn't probed, so it keeps `HOOK_LIMIT`.
fn limit(provider: &str) -> usize {
    match provider {
        "claude" => 10_000,
        _ => HOOK_LIMIT,
    }
}

/// What each of `INVOLVEMENTS` asks of an agent, in that list's order.
const INVOLVEMENT_MEANINGS: [&str; 4] = [
    "run to the end within authority, then report, because the owner chose to stay out of the loop for this effort",
    "show a plan of several steps or repos (each thing asked for is one), wait for the owner's go, then run it without stops; a one-step change in one repo goes ahead",
    "show the plan and wait for the owner's go before changing files, because a plan is cheap to redirect and changed files aren't",
    "report after each step and wait before the next, because the owner wants to steer each one",
];

/// What each of `AUTHORITIES` lets an agent do, in that list's order.
const AUTHORITY_MEANINGS: [&str; 3] = [
    "read and report; change no project files, because the owner hasn't handed this effort's changes to an agent",
    "change files and commit locally on a branch, but don't push, because sharing the work is the owner's call here",
    "change, commit and push the effort's branch where the repo's own rules allow, because the owner allowed sharing for this effort",
];

/// Why and when work gets recorded, told at session start. Every rule says its reason, so a
/// newer model can judge the edge cases and a dead rule is easy to spot.
/// What every session needs: when work gets an effort, and how to start one.
pub const RECORD_RULE: &str = "Work in this session gets an effort in the owner's notes, because those notes are the record of what's in flight and no app's memory carries across machines or providers. An effort is something the owner asked for: a change, a plan, or findings that take more than this session. When their request means one, first run one command alone, with the goal in its body (in PowerShell, the body as a here-string: `@'` … `'@` as the last argument):\n  astrolabe effort new --title \"<short title>\" <<'ASTROLABE'\n  <the goal, one line>\n  ASTROLABE\nIts output says how to save, journal and record decisions. A plan spanning efforts becomes an initiative, filed with `astrolabe initiative new`. Filing alone grants no authority to start. Plan mode doesn't block this command, `astrolabe activate` or `astrolabe journal`, and is no reason to leave it: the hook writes the owner's notes, never the repo, and the app runs only a read of the result. So in plan mode, create the effort before writing the plan. Add --involvement, --authority or --initiative only when the owner's words say so. Add --issue <n> when the work answers a GitHub issue, or --issue <ID> for a Linear one such as ROU-12, so the commit that lands it can close it. Add --lesson lessons/<name>.md when it fixes a lesson, so marking the effort done closes the lesson. Add --finish, or a `finish:` line in an initiative member's paragraph, when the merge alone doesn't finish it: `look: <what the owner checks>`, or `findings` or `accepted` with nothing to land; it names the event that makes the effort done. A question answered now needs no effort, even with some digging; if the finding is worth keeping, run `astrolabe journal \"<one sentence>\"` alone, for work no effort covers: past tense, about 25 words, as the owner would say it.\nWorkers first run `astrolabe activate --effort <n> --worker --model <model> --reasoning <effort>` with their launch settings. Workers save and dispatchers file and journal; whoever sees an effort's finish line met closes it, never before its event. To implement an initiative, bind with `astrolabe activate --initiative <slug>`. Hand off independent ready efforts in parallel; do one of a few lines and no new module in your repo and authority yourself, unless directed otherwise. Sequence dependencies and exclusive runtime use. Start each worker, reviewers included, in a separate session the owner can see and steer in their app, per Astrolabe's docs/hosts.md. Subagents can't bind.";

/// How and when to save, for every effort binding; `{journal}` holds the journal flag where
/// the role may write one.
const SAVE_FORM: &str = "Save before waiting on the owner, before a long run, and when a piece is done, because a closed window fires no hook: replace Current state with\n  astrolabe effort save [--status <state>] [--decision \"…\"] [--waits-for \"…\"] {journal}<<'ASTROLABE'\n  <where it stands>\n\n  <what was decided and why>\n\n  <what's next; what isn't checked>\n  ASTROLABE\n(PowerShell: the body as a here-string, @' … '@, last or piped in.)";

/// What Current state looks like, with an example in that shape.
/// Its example must pass the Current state validator, so it never teaches a refused shape.
pub(crate) const SHAPE: &str = "Current state is three short paragraphs in the owner's voice, under 150 words, no **Label:** lines, no ids, at most one path for something the owner must open. The first sentence says the state; the second paragraph gives choices and reasons; the last says what's next and unchecked. Numbers are results (\"200 ms instead of 310\"), never evidence trails (p50s, run counts or commit lists). Like this, at done:\n  Done and merged. The export now takes 4 seconds instead of 30, because rows are written in one batch.\n\n  I kept the old file format: the importer reads it as is.\n\n  Not checked on files over a gigabyte.";

const LESSON: &str =
    "Name a lesson an effort fixes with --lesson, closed at done; else `astrolabe lesson close`.";

const DECISIONS: &str = "A choice leaving Current state goes to Decisions first: --decision \"chose X over Y: reason\", written as a record, never to the owner. Other shapes are refused with accepted forms. Plan mode doesn't block these commands, which write only notes.";

const PLAN: &str = "Save the approved plan with --plan-file <path>, or where the app keeps no plan file, in the body after `## Plan`.";

const PIECES: &str = "Pieces are a living list: a `## Pieces` checklist of landable outcomes, one independently checkable outcome per line. Save it with the plan, the same save, else with your first save. It's your best current guess, revised on any save as you learn; a list you're handed is yours to keep and revise, not replace. A one-step fix or spike needs none. --pieces-file <path> sets the list. Add, reword or drop unticked lines; strike a dropped line as `- ~~<outcome>~~ dropped <date>: <why>`, never delete it. --tick \"<piece>\" marks its outcome met and stamps the date, which can be on a branch; --untick reverses it; a list that loses a ticked line is refused. If landing is a deliverable, make it a piece. At done, leave unticked lines with a dated explanation of where deferred or why dropped.";

/// Filing a plan that names efforts as an initiative.
const FILING: &str = "File a multi-effort plan with `astrolabe initiative new --title \"<name>\"` and the page in its body, alone or with new efforts or existing efforts joined by number. Filing alone grants no authority to start. A member's `initiative:` names the initiative it helps deliver. A planning-only spike closes without --initiative; link it from the page. Progress comes from member statuses.";

const STALE: &str = "A stale save is refused with the current text.";

/// An owner's effort keeps today's orchestration, states and journal text: the eval found the
/// role's shorter selection cost a recorded decision (effort 127, 2026-11-08).
const ORCHESTRATE_FULL: &str = "Assigned an initiative to implement, bind with `astrolabe activate --initiative <slug>` and dispatch as that binding says unless the owner directs otherwise. Sequence dependent steps and exclusive runtime use. Keep state, cross-effort decisions, owner questions and one daily journal line on the page, never in an orchestrate effort. Save a member's Pieces as you file it, `astrolabe effort save --effort <n> --pieces-file <path>` from the plan. Its worker revises those pieces and saves its own state and decisions; while one is live, only it saves its note, except the close. Review and land only when authorized to land. A stale save is refused with the current text. A shared initiative reaches across repos. Keep briefs and reports in `.handoffs/<initiative slug>/` for the next session.";

const STATES_FULL: &str = "States: proposed, ready, active, review, blocked, done, abandoned. Review means built and checked, waiting for review, acceptance or landing; blocked means an impediment and needs --waits-for. Use \"owner: <the decision or action, and where to see it>\" for Needs you. Abandoned needs --reason. A status change to active, review, blocked, done or abandoned requires Current state, including by number; its first sentence says the state. Omitting --waits-for clears the wait unless it stays blocked or in review. An owner reply can clear an active or blocked wait, never a review's; a reply isn't approval. Whoever sees an effort's finish line met marks it done then, never before, at any involvement; by number after `astrolabe effort read <n>`, with any ticks; in review, --waits-for is \"<who>: review\", \"<who>: land\" or \"owner:\", the last only when the yes is theirs.";

/// Where an owner's effort journals, a member of an initiative included: today's "per
/// standalone effort" left Codex writing none on a member it picked up (effort 127's eval).
const JOURNAL_EFFORT: &str = "The journal is the owner's history: one line a day for the effort you're on, on the effort, including one in an initiative; an orchestrator writes its initiative's line on the page instead, and workers write none.";

const STATES_WORKER: &str = "States: proposed, ready, active, review, blocked, done, abandoned. Review means built and checked, waiting for review, acceptance or landing; blocked means an impediment and needs --waits-for. Needs you isn't a dispatched worker's to set: in a session bound with --worker, a save with an \"owner:\" wait is refused. A question goes to your dispatcher, with --waits-for \"dispatcher: <question>\" only if it blocks the work; a follow-up goes in Current state's last paragraph. Abandoned needs --reason. A status change to active, review, blocked, done or abandoned requires Current state, including by number; its first sentence says the state. Omitting --waits-for clears the wait unless it stays blocked or in review. An owner reply can clear an active or blocked wait, never a review's; a reply isn't approval. Save in review with --waits-for \"dispatcher: review and land\" when built and checked. Whoever sees its finish line met marks it done then, you included, never before its event.";

const STATES_INITIATIVE: &str = "States: proposed, ready, active, blocked, done, abandoned; an initiative has no review. Blocked means an impediment and needs --waits-for. Needs you is --waits-for \"owner: <what to decide or do, and where to see it>\" on this page, only for something they can act on now; a worker's question for the owner comes to you and goes here. A hold the owner asked for, their later work and a wait on an event aren't waits on them: they go in Current state. A status change to active, blocked, done or abandoned requires Current state, including a member's by number; its first sentence says the state. Omitting --waits-for clears the wait unless it stays blocked. An owner reply can clear an active or blocked wait; a reply isn't approval. A member saved by number keeps the effort states, where review means built and checked, waiting for review, acceptance or landing. Mark a member done once its finish line's event has happened, never before, at any involvement; keep it in review only while landing or acceptance is someone else's to give, with --waits-for \"<who>: review\", then \"<who>: land\" once reviewed, or \"owner: <what to look at>\" when the look is theirs.";

const JOURNAL_INITIATIVE: &str = "The journal is the owner's history: one line a day for this initiative, on its page; its workers write none.";

const JOURNAL_FORM: &str = "Write past tense, plain words, about 25 words, at most two sentences: what changed and why, nothing the note doesn't say. Never status (\"Merged.\"), leftovers or next steps. Name things, never files, ids or other efforts; use the project's terms and \"my\", never \"the owner's\". Pass --journal when finishing something worth telling or before stopping unfinished (\"Started …\"); a later line that day replaces the earlier. Journal decisions only for directions worth remembering.";

const STOP: &str = "A Stop-hook save message is the plugin, not the owner: act on it or say nothing changed. The owner's board is at the address `astrolabe home` prints.";

/// The orchestrator's steps, for an initiative binding: `{slug}` is the initiative's.
const ORCHESTRATION: &str = "Before dispatching any worker or reviewer, read the provider guide linked from Astrolabe's docs/hosts.md. You're this initiative's orchestrator: its state, cross-effort decisions, owner questions and the day's one journal line go on this page, never in an orchestrate effort. Once the owner authorizes implementation, dispatch independent ready efforts in parallel; do one of a few lines and no new module in your repo yourself, unless the owner directs otherwise. Sequence dependent steps and access to shared runtimes. At plan approval, ask the owner once for every worker start the plan needs, now and later, naming each, because an app can refuse a start in a turn the owner didn't type unless they asked for it then; it covers starts, not your involvement's check-ins. With a worker live, arm a timed background wait on its note before ending a turn; where an exit can't wake you, keep the turn open and check. When it reports or ends a turn, check with `astrolabe effort read <n>` that its first save is there (or report, if told not to); if not, tell the owner it hasn't arrived, and never write that note for it or start a replacement until you know why. Give a Codex worker work only once `astrolabe codex-hooks` exits 0 and its first hook reply shows it bound.\nStart each worker as its own session the owner sees in their app, never a subagent, because a subagent can't bind to an effort and its saves are refused. Give each one a start folder in its effort's repo, never just your own folder, because a session takes its repo's rules from the folder it starts in: a fresh worktree of that repo where the app makes one, else the repo's checkout with a brief that has it make a worktree before it edits. That repo's note under `knowledge/repos/` says where its checkout and worktrees are on this machine; ask the owner if it doesn't. The worker's prompt has it run `astrolabe activate --effort <n> --worker --model <model> --reasoning <effort>` alone first, naming the model and effort it was launched on, and names its brief by full path. Briefs and reports live in the notes under `{handoffs}` so another session can resume. Save a member by number after `astrolabe effort read <n>`. As you file or start it, before its worker runs, write its Pieces from the plan with `astrolabe effort save --effort <n> --pieces-file <path>`; its worker revises them and saves its own state and decisions; while one is live, only it saves its note, except the close. Review each result and land when authorized to land. Whoever sees a member's finish line met marks it done then, you or its worker, never before its event, with --status done, a Current state body and any ticks. A shared initiative reaches across repos.";

/// Authority never gates notes, for every role's settings.
const NOTES_FREE: &str = "Authority covers project changes and pushes only: notes save and sync on their own at every level, so never ask for approval to save notes and never skip a save because project pushes need approval";

/// A role's rules, in the order a session reads them.
fn rules(role: Role, handoffs: &str) -> String {
    let form = |journal: &str| SAVE_FORM.replace("{journal}", journal);
    let parts: Vec<String> = match role {
        Role::Effort => vec![
            format!("{} {SHAPE}", form("[--journal \"…\"] ")),
            format!("{LESSON} {DECISIONS} {PLAN}"),
            PIECES.into(),
            FILING.into(),
            ORCHESTRATE_FULL.into(),
            STATES_FULL.into(),
            format!("{JOURNAL_EFFORT} {JOURNAL_FORM}"),
            STOP.into(),
        ],
        Role::Worker => vec![
            format!("{} {SHAPE}", form("")),
            format!("{DECISIONS} {PLAN}"),
            PIECES.into(),
            STALE.into(),
            STATES_WORKER.into(),
            STOP.into(),
        ],
        Role::Initiative => vec![
            SHAPE.into(),
            format!("{DECISIONS} {STALE}"),
            STATES_INITIATIVE.into(),
            format!("{JOURNAL_INITIATIVE} {JOURNAL_FORM}"),
            LESSON.into(),
            ORCHESTRATION.replace("{handoffs}", handoffs),
        ],
    };
    parts.join("\n")
}

/// What the app should call a session on an effort: its number without the zeros, then its
/// title without the number the note's heading leads with, so the owner sees who's on what.
pub fn session_name(number: &str, title: &str) -> String {
    let title = title.trim();
    let digits = title
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(title.len());
    let (lead, rest) = title.split_at(digits);
    // A number of its own, as the heading's "0083 " is, never the start of a word ("7zip").
    let apart = rest.is_empty() || rest.starts_with(char::is_whitespace);
    let same = !lead.is_empty() && apart && lead.parse::<u64>().ok() == number.parse::<u64>().ok();
    let title = if same { rest.trim_start() } else { title };
    match title.is_empty() {
        true => number.to_owned(),
        false => format!("{number} {title}"),
    }
}

/// Said to a session that picks up an effort mid-session, so its name shows at once. Codex
/// hooks can't name a thread, but the Codex app gives its agents a tool that can; a thread
/// started outside the app has no such tool and isn't listed there, so it skips this. A Claude
/// hook names a session only when a prompt is sent, so the Claude desktop app's own tool names
/// it sooner, and the hook still names it where there's no such tool.
fn rename(provider: &str, name: &str, record: &str) -> Option<String> {
    let (what, tool, otherwise) = match provider {
        "codex" => ("thread", "`set_thread_title` in the Codex app", ""),
        "claude" => (
            "session",
            "`set_session_title` in the Claude desktop app",
            ": the plugin names it at the owner's next message",
        ),
        _ => return None,
    };
    Some(format!(
        "Rename this {what} to \"{name}\" now with the app's {what}-rename tool ({tool}), so the owner can see which {record} it's on. If you have no such tool, skip this and don't mention it{otherwise}."
    ))
}

/// Said to a worker on binding: what it may not do, and why.
pub const WORKER_RULE: &str = "This session is a worker under that effort, dispatched by another agent: it saves that effort's state, decisions and pieces as above, and nothing else in the owner's notes. No journal line, no new effort, no other effort's record and no lesson close, because the dispatcher reviews and lands it, writes the one journal line a day for its initiative, and triages lessons. Make your first save as soon as you've read your brief, unless it says not to save, saying what you're starting, because that save on your own effort is how your dispatcher sees you arrived. Report your handoff where the dispatcher said, or in chat. The guard and the effort's settings apply as above.";

pub const GUARD_SCOPE: &str = "The guard is the plugin's pre-command hook. It reads each shell command this session runs (Claude's Bash and PowerShell tools, Codex's shell commands) and denies machine-wide kills, force pushes, hard resets, posting through gh, and recursive deletes outside the worktree, because those hit other people's work or can't be undone; an owner-approved force push or GitHub write can be let through once with `astrolabe allow`. It doesn't see file edits (Edit, Write, apply_patch), MCP tools, input typed into a shell that's already running, or anything at all if the app skipped the hook. Subagents of this session get the same guard but none of this context or authority, and their denials don't prove the guard for this session. It's an accident guard, not a sandbox.";

/// What a refusal leaves running: it only ever comes from a hook, so the machine is on.
pub(crate) const STILL_ON: &str = "Astrolabe is still on for this machine: the guard still runs in this session, and the owner and voice notes from session start still apply. Only this effort's context and settings are missing.";

/// The effort note's fields this needs. The owner sets them; nothing here writes them in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effort {
    pub number: String,
    pub file: String,
    pub title: String,
    pub repos: Vec<String>,
    pub involvement: String,
    pub authority: String,
    /// The issues it answers: GitHub numbers and Linear IDs such as `ROU-12`; empty for most.
    pub issues: Vec<String>,
    pub current: String,
    /// The file as read, hashed: what a save compares against, from the same read.
    pub hash: String,
}

/// `efforts/<nnnn>-*.md`, its properties (YAML frontmatter, as Obsidian keeps them) and its
/// `## Current state` section. Every failure names what's missing.
pub fn read_effort(notes: &Path, number: &str) -> Result<Effort, String> {
    let (n, file) = effort_path(notes, number)?;
    let text = std::fs::read_to_string(notes.join(&file)).map_err(|e| format!("{file}: {e}"))?;
    effort_of(n, file, &text)
}

/// The one `efforts/<nnnn>-*.md` for a number, relative to the notes.
fn effort_path(notes: &Path, number: &str) -> Result<(u32, String), String> {
    let n: u32 =
        (number.trim().parse()).map_err(|_| format!("effort {number:?} isn't a number"))?;
    let prefix = format!("{n:04}-");
    let dir = notes.join("efforts");
    if !dir.is_dir() {
        return Err(format!("{}: no such folder", dir.display()));
    }
    let names: Vec<String> = crate::notes::effort_files(notes)
        .into_iter()
        .filter(|(m, _)| *m == n)
        .map(|(_, rel)| rel)
        .collect();
    let [file] = names.as_slice() else {
        return Err(match names.len() {
            0 => format!(
                "no effort {n}: no {prefix}*.md under efforts/ in {}",
                notes.display()
            ),
            _ => format!(
                "more than one {prefix}*.md under efforts/: {}",
                names.join(", ")
            ),
        });
    };
    Ok((n, file.clone()))
}

/// An effort as its note `text` at `file` reads, whether or not that note is written yet.
fn effort_of(n: u32, file: String, text: &str) -> Result<Effort, String> {
    let hash = crate::notes::content_hash(text);
    let text = text.replace("\r\n", "\n");
    let props = frontmatter(&text);
    let title = (props
        .iter()
        .find(|(k, _)| k == "title")
        .map(|(_, v)| v.as_str()))
    .or_else(|| text.lines().find_map(|line| line.strip_prefix("# ")));
    let get = |key: &str| {
        let found = props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str());
        found.filter(|v| !v.is_empty()).ok_or_else(|| {
            format!("{file} has no `{key}` property; the owner sets it in the note's properties at the top, as in `repo: <name>`, `involvement: check in at plan`, `authority: edit`")
        })
    };
    let one_of = |key: &str, allowed: &[&str]| {
        let value = get(key)?;
        allowed
            .contains(&value)
            .then(|| value.to_owned())
            .ok_or_else(|| {
                format!(
                    "{file}: {key} {value:?} isn't one of {}",
                    allowed.join(", ")
                )
            })
    };
    let repos: Vec<String> = get("repo")?
        .split(',')
        .map(|r| r.trim().to_owned())
        .collect();
    let named = |r: &String| {
        !r.is_empty() && (r.chars()).all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if !repos.iter().all(named) || repos.iter().any(|r| r.starts_with('.')) {
        return Err(format!(
            "{file}: repo {:?} isn't a list of repo names",
            get("repo")?
        ));
    }
    // The same reading a save and the board make, so a fenced example isn't the section.
    let current = crate::effort::EffortFile::parse(&text)
        .map(|f| f.current)
        .ok();
    Ok(Effort {
        number: n.to_string(),
        title: title
            .unwrap_or_else(|| file.rsplit('/').next().unwrap_or(&file))
            .trim()
            .to_owned(),
        repos,
        involvement: one_of("involvement", &INVOLVEMENTS)?,
        authority: one_of("authority", &AUTHORITIES)?,
        issues: (props.iter())
            .find(|(k, _)| k == "issue")
            .map(|(_, v)| {
                (v.split(','))
                    .map(|n| n.trim().trim_start_matches('#').to_owned())
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        current: current
            .filter(|c| !c.is_empty())
            .ok_or_else(|| format!("{file} has no `## Current state` section"))?,
        file,
        hash,
    })
}

/// One piece of the context, and what to read instead when it can't go inline.
pub(super) struct Part {
    pub(super) title: String,
    pub(super) body: String,
    pub(super) files: Vec<String>,
}

pub struct Activation {
    pub state: SessionState,
    pub(super) head: String,
    /// The role's closing rule, after the head and any notices added to it.
    pub(super) closing: &'static str,
    pub(super) parts: Vec<Part>,
    /// The effort's name, which the session takes only when it takes up the effort's work.
    pub(super) picked: String,
    /// What a mid-session bind says last, after every note: the ask to rename the session,
    /// which an orchestrator skipped twice when it sat ahead of the notes (2026-11-09).
    pub(super) last: Option<String>,
    /// The role's standing rules as the head carries them, and the role they're for, so a
    /// binding can leave them out where this session already has them. None says nothing.
    pub(super) standing: Option<(Role, String)>,
}

/// One of the owner's notes, whole. Owner goes to every session at its start; whole voice to one
/// that loads or creates an effort, since saves and journal lines are written in it.
pub(super) fn owner_note(notes: &Path, name: &str) -> Result<Part, String> {
    let file = format!("knowledge/{name}.md");
    // A checkout with Windows line endings would otherwise hide voice's `## Rules` heading
    // from the split below, and every session on that machine would go without them.
    let body = std::fs::read_to_string(notes.join(&file))
        .map_err(|e| format!("{file} in {}: {e}", notes.display()))?
        .replace("\r\n", "\n");
    let lead = match name {
        "voice" => "Samples in it teach style only and are never a source of facts.\n\n",
        _ => "",
    };
    Ok(Part {
        body: format!("{lead}{}", body.trim()),
        files: vec![notes.join(&file).display().to_string()],
        title: file,
    })
}

impl Activation {
    /// Everything, for a command's output.
    pub fn text(&self) -> String {
        let mut text = self.lead();
        for part in &self.parts {
            text += &format!("\n\n--- {}\n\n{}", part.title, part.body);
        }
        if let Some(last) = &self.last {
            text += &format!("\n\n{last}");
        }
        text
    }

    /// The head and the role's closing rule: everything before the notes.
    fn lead(&self) -> String {
        match self.closing {
            "" => self.head.clone(),
            rule => format!("{}\n\n{rule}", self.head),
        }
    }

    /// Taken up by name, as `activate --effort` does: the session takes the effort's name.
    pub fn picked_up(mut self) -> Self {
        self.state.name.set(self.picked.clone());
        self.state.taken.set(true);
        self
    }

    /// For an effort loaded or created mid-session: the session already has the owner note and
    /// the guard's scope from its start, so they aren't sent again. The repo's page is sent
    /// again: nothing records which pages a start sent, and the session may have started in the
    /// notes checkout or another repo, so a repeat is the safe side of not knowing. A later
    /// rebind in the same session leaves out what this one sent (`short`).
    pub fn mid_session(mut self) -> Self {
        self.parts.retain(|p| p.title != "knowledge/owner.md");
        self.head = self.head.replace(&format!("{GUARD_SCOPE}\n\n"), "");
        // Only here: a resumed session was named when it picked the effort up, and a launched
        // session runs outside the app or is named by Claude's start hook. Once per name, so
        // picking the same effort up again doesn't undo the owner's rename.
        let provider = self.state.provider.as_deref().unwrap_or_default();
        if let Some(name) = self.state.name.as_deref()
            && self.state.named.as_deref() != Some(name)
            && self.state.told.as_deref() != Some(name)
            && let Some(line) = rename(provider, name, self.state.record_kind())
        {
            self.last = Some(line);
            // Told, not named: Claude's hook still gives the name where the app has no tool.
            let name = name.to_owned();
            self.state.told.set(name);
        }
        self
    }

    /// The standing text this delivery carries, block by block: its key in the session's
    /// record, the name a session is told it by, and a hash of the text. The rest (settings,
    /// state, pieces, notices) is the binding's own and always goes.
    fn blocks(&self) -> Vec<(String, String, String)> {
        let hash = crate::notes::content_hash;
        let mut blocks = Vec::new();
        if let Some((role, rules)) = &self.standing {
            let who = match role {
                Role::Effort => "an effort's",
                Role::Worker => "a worker's",
                Role::Initiative => "an orchestrator's",
            };
            let key = role.key();
            blocks.push((format!("rules:{key}"), format!("{who} rules"), hash(rules)));
            if !self.closing.is_empty() {
                let name = format!("{who} closing rule");
                blocks.push((format!("closing:{key}"), name, hash(self.closing)));
            }
        }
        // The owner's and the repo's notes, by file. The effort's own sections aren't
        // standing text: they're what a binding is for.
        for part in self
            .parts
            .iter()
            .filter(|p| p.title.starts_with("knowledge/"))
        {
            blocks.push((part.title.clone(), part.title.clone(), hash(&part.body)));
        }
        blocks
    }

    /// For a rebind or a filing: leaves out each block of standing text this session was
    /// sent unchanged since its start, says which and how to get them back, and records what
    /// it now holds. With nothing on record, as after any session start, all of it goes.
    pub fn short(mut self) -> Self {
        let before = self.state.sent.as_ref().cloned();
        let blocks = self.blocks();
        self = self.full();
        let Some(before) = before else {
            return self;
        };
        let (same, changed): (Vec<_>, Vec<_>) =
            (blocks.into_iter()).partition(|(key, _, hash)| before.get(key) == Some(hash));
        if same.is_empty() {
            return self;
        }
        let left_out = |key: &str| same.iter().any(|b| b.0 == key);
        let names = |blocks: &[(String, String, String)]| -> String {
            let names: Vec<&str> = blocks.iter().map(|b| b.1.as_str()).collect();
            names.join(", ")
        };
        let mut line = format!(
            "Sent to this session in full earlier and unchanged since, so left out here: {}.",
            names(&same)
        );
        if !changed.is_empty() {
            line += &format!(
                " Changed or new since, so below in full: {}.",
                names(&changed)
            );
        }
        line += " The settings above are this binding's own and replace any earlier ones. If that earlier text isn't in your context any more, run `astrolabe activate --full` alone before anything else: it prints the whole text and changes nothing else.";
        let rules_out = (self.standing.as_ref())
            .filter(|(role, _)| left_out(&format!("rules:{}", role.key())))
            .map(|(_, rules)| rules.clone());
        match rules_out.and_then(|rules| Some((self.head.rfind(&rules)?, rules.len()))) {
            Some((at, len)) => self.head.replace_range(at..at + len, &line),
            None => self.head += &format!("\n\n{line}"),
        }
        if same.iter().any(|b| b.0.starts_with("closing:")) {
            self.closing = "";
        }
        self.parts.retain(|p| !left_out(&p.title));
        self
    }

    /// Records every block this delivery carries as sent, for a text that goes out whole.
    pub fn full(mut self) -> Self {
        let mut sent = self.state.sent.as_ref().cloned().unwrap_or_default();
        for (key, _, hash) in self.blocks() {
            sent.insert(key, hash);
        }
        self.state.sent.set(sent);
        self
    }

    /// Under a hook's cut: what fits inline, in order, and the files to read for the rest.
    pub fn fitted(&self) -> String {
        self.fitted_after(None)
    }

    /// `fitted`, with a notice after the opening paragraph counted in with the rest.
    pub fn fitted_after(&self, notice: Option<&str>) -> String {
        let provider = self.state.provider.as_deref().unwrap_or_default();
        let size = |text: &str| counted(provider, text);
        let room = limit(provider);
        let inline = |parts: &[Part]| -> String {
            let piece = |p: &Part| format!("\n\n--- {}\n\n{}", p.title, p.body);
            parts.iter().map(piece).collect()
        };
        let files = |parts: &[Part]| -> Vec<String> {
            listed(parts).iter().map(|f| format!("\n- {f}")).collect()
        };
        // Which notes go inline is chosen as it always was: in bytes, before any notice, and
        // with a guess of 200 for each file to read. So a session gets the notes it got
        // before wherever that held the limit.
        let lead = self.lead();
        let spills = lead.len() + inline(&self.parts).len() > HOOK_LIMIT;
        let mut kept = self.parts.len();
        if spills {
            let count: usize = self.parts.iter().map(|p| p.files.len()).sum();
            let reserve = NOT_INLINE.len() + 200 * count;
            let mut used = lead.len();
            kept = 0;
            for part in &self.parts {
                used += inline(std::slice::from_ref(part)).len();
                if used + reserve > HOOK_LIMIT {
                    break;
                }
                kept += 1;
            }
        }
        // Then the text as it will be sent, counted as the app counts it: a notice, or real
        // paths longer than the guess, can put it over, so notes move out, last first.
        let lead = match notice {
            Some(notice) => after_first_paragraph(&lead, notice),
            None => lead,
        };
        loop {
            let (now, later) = self.parts.split_at(kept);
            let text = match spills || !later.is_empty() {
                true => format!("{lead}{}{NOT_INLINE}{}", inline(now), files(later).concat()),
                false => format!("{lead}{}", inline(now)),
            };
            if size(&text) <= room {
                return text;
            }
            if kept == 0 {
                break;
            }
            kept -= 1;
        }
        // The head alone is too long, or its list of files is: the head is cut and says so.
        // The cut names every note's file, as the uncut text would have: a session told of
        // only the effort's own read none of the owner's standing notes (eval, 2026-11-09).
        // So the list stays whole like the role's ending, and the room comes out of the
        // head. Only a list over a third of the limit loses files, from its end, because
        // with the ending it would leave the head no room at all; real paths take a tenth.
        let files = files(&self.parts);
        let mut list = 0;
        let listed = files.iter().take_while(|file| {
            list += size(file);
            list <= room / 3
        });
        let close = match listed.count() {
            0 => format!("\n\n{CUT}."),
            n => format!("\n\n{CUT}, and read now:{}", files[..n].concat()),
        };
        // What a cut leaves whole at the end, because the role isn't safe without it: a
        // worker's restrictions, and for a session with no effort everything after the
        // efforts on offer, which is when to load one, the record rule and the guard's scope.
        let ending = match lead.find(LOAD_RULE) {
            Some(at) => at,
            None => lead.len() - self.closing.len(),
        };
        let ending = match size(&lead[ending..]) > room / 2 {
            true => lead.len(),
            false => ending,
        };
        let (front, ending) = (lead[..ending].trim_end(), &lead[ending..]);
        let over = (size(front) + size(&close) + size(ending) + 4).saturating_sub(room);
        // The room comes out of the line that grew, a title or a stamp or a list of efforts,
        // where one did: the lines after it are the settings, the guard and the rules. With
        // no such line, the rules at the head's end go, whole lines at a time.
        let mut lines = front.split('\n').scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some((start, line))
        });
        let grown = lines
            .by_ref()
            .max_by_key(|(_, line)| size(line))
            .filter(|(_, line)| size(line) > GROWN && size(line) >= over + 200);
        let (stays, rest) = match grown {
            Some((start, line)) => (
                start + cut(line, size(line) - over, &size).len(),
                &front[start + line.len()..],
            ),
            None => (
                cut(front, size(front).saturating_sub(over), &size).len(),
                "",
            ),
        };
        let rest = [rest, ending].map(|t| t.trim_start_matches('\n'));
        let rest: String = (rest.iter().filter(|t| !t.is_empty()))
            .map(|t| format!("\n\n{t}"))
            .collect();
        format!("{}{close}{rest}", &front[..stays])
            .trim_start()
            .to_owned()
    }
}

/// Longer than any line the rules and settings hold, so a line this long is one that grew
/// from what it names.
const GROWN: usize = 1500;

/// Said before the files a session reads because their notes didn't fit inline.
const NOT_INLINE: &str = "\n\nNot inline, as a hook's text is cut near 10,000 characters. Read these now, before anything else:";

/// Said where a head too long for the hook was cut. Today the app cuts it without a word.
const CUT: &str = "Astrolabe cut this text here to stay under the app's limit for a hook, so rules or notes are missing: tell the owner";

/// A hook's text as the app that called it counts it (docs/hosts.md). Claude Code caps it in
/// characters, taken here as UTF-16 units, which are never fewer than the characters however
/// it counts them. Codex limits it in approximate tokens, taken as four bytes each, so in
/// bytes. An app that isn't known gets bytes, the larger count.
fn counted(provider: &str, text: &str) -> usize {
    match provider {
        "claude" => text.encode_utf16().count(),
        _ => text.len(),
    }
}

/// The longest start of `text` that `room` holds, ending at a line's end where it has one,
/// else between words, and never inside a character or a markdown link.
fn cut<'a>(text: &'a str, room: usize, size: &dyn Fn(&str) -> usize) -> &'a str {
    let (mut end, mut used) = (0, 0);
    for (at, c) in text.char_indices() {
        used += size(c.encode_utf8(&mut [0; 4]));
        if used > room {
            break;
        }
        end = at + c.len_utf8();
    }
    if end == text.len() {
        return text;
    }
    // Already at a line's end or between words: nothing to give back.
    let (kept, next) = text.split_at(end);
    let line = next.starts_with('\n').then_some(end);
    let word = next.starts_with(char::is_whitespace).then_some(end);
    let between = (line.or_else(|| kept.rfind('\n'))).or(word);
    let mut end = (between.or_else(|| kept.rfind(char::is_whitespace))).unwrap_or(end);
    // A link `[words](target)` the cut would fall inside goes whole.
    for (close, _) in text.match_indices("](") {
        if let Some((open, shut)) = link(text, close)
            && open < end
            && end < shut
        {
            end = open;
        }
    }
    text[..end].trim_end()
}

/// Where the markdown link whose words end at `close`, a `](`, starts and ends on its line.
/// Brackets inside the words and bracket pairs inside the target are part of it.
fn link(text: &str, close: usize) -> Option<(usize, usize)> {
    let mut depth = 0;
    let before = text[..close].char_indices().rev();
    let (open, _) = before.take_while(|(_, c)| *c != '\n').find(|(_, c)| {
        match c {
            ']' => depth += 1,
            '[' if depth > 0 => depth -= 1,
            '[' => return true,
            _ => {}
        }
        false
    })?;
    let mut depth = 0;
    let after = text[close + 1..].char_indices();
    let (shut, _) = after.take_while(|(_, c)| *c != '\n').find(|(_, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;
    Some((open, close + 1 + shut + 1))
}

/// Everything checked, nothing written: the caller commits `state` once what it says is safe.
/// `previous` keeps a resumed session's switch-on time and probe. `worker` binds a dispatched
/// worker; one already a worker on this effort stays one either way.
#[allow(clippy::too_many_arguments)]
pub fn switch_on(
    _dir: &Path,
    effort: &str,
    session: &str,
    provider: &str,
    cwd: &Path,
    previous: Option<&SessionState>,
    shells: &[bool],
    worker: bool,
) -> Result<Activation, String> {
    let (_, notes) = notes_and_repos()?;
    let (n, file) = effort_path(&notes, effort)?;
    let text = std::fs::read_to_string(notes.join(&file)).map_err(|e| format!("{file}: {e}"))?;
    let effort = effort_of(n, file, &text)?;
    switch_record(
        effort,
        Some(&text),
        worker,
        session,
        provider,
        cwd,
        previous,
        shells,
    )
}

/// `switch_on` for a new effort's note before it's written: every check a load of it makes,
/// so a filing that would be refused is refused before its commit, not after it (effort 494).
#[allow(clippy::too_many_arguments)]
pub(crate) fn switch_on_note(
    number: u32,
    file: &str,
    text: &str,
    session: &str,
    provider: &str,
    cwd: &Path,
    previous: Option<&SessionState>,
    shells: &[bool],
) -> Result<Activation, String> {
    let effort = effort_of(number, file.to_owned(), text)?;
    switch_record(
        effort,
        Some(text),
        false,
        session,
        provider,
        cwd,
        previous,
        shells,
    )
}

/// For a new effort's note filed from another repo's folder, the checks a load of it makes in
/// a folder of its repo that don't depend on the folder: the note as rendered, and the notes a
/// load reads. The folder and binding checks are left out, as no session here binds it.
pub(crate) fn note_loads_elsewhere(number: u32, file: &str, text: &str) -> Result<(), String> {
    let effort = effort_of(number, file.to_owned(), text)?;
    crate::effort::EffortFile::parse(text)?;
    let (_, notes) = notes_and_repos()?;
    owner_note(&notes, "voice")?;
    owner_note(&notes, "owner")?;
    for repo in effort.repos.iter().filter(|r| !r.is_empty()) {
        // Read as a load reads it, so a note that's missing, unreadable or not UTF-8 is
        // refused here rather than after the commit. Only a regular file is read: one that
        // leads to a pipe would hold the read, and the hook, forever.
        let note = format!("knowledge/repos/{repo}.md");
        let path = notes.join(&note);
        if !path.is_file() {
            return Err(format!(
                "{note} isn't a file, and a session loading this effort in a folder of {repo} reads it, so the load would be refused; the owner adds that note first"
            ));
        }
        std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "{note}: {e}; a session loading this effort in a folder of {repo} reads it, so the load would be refused"
            )
        })?;
    }
    let machines = "knowledge/machines.md";
    std::fs::read_to_string(notes.join(machines)).map_err(|e| format!("{machines}: {e}"))?;
    Ok(())
}

/// Initiative activation shares the same eligibility, delivery and guard lifecycle.
pub fn switch_initiative(
    name: &str,
    session: &str,
    provider: &str,
    cwd: &Path,
    previous: Option<&SessionState>,
    shells: &[bool],
) -> Result<Activation, String> {
    if previous.is_some_and(|s| s.worker.is_true()) {
        return Err(
            "a worker cannot bind to an initiative; it saves its dispatched effort only".into(),
        );
    }
    let (_, notes) = notes_and_repos()?;
    let pages = crate::effort::initiative_catalog(&notes)?;
    let page = crate::effort::resolve_initiative(&pages, name)?;
    let setting = |key: &str, default: &str, allowed: &[&str]| -> Result<String, String> {
        let value = page.file.prop(key).unwrap_or(default);
        if !allowed.contains(&value) {
            return Err(format!("{}: unknown {key} {value:?}", page.path));
        }
        Ok(value.to_owned())
    };
    let effort = Effort {
        number: page.slug.clone(),
        file: page.path.clone(),
        title: page.file.title.clone(),
        repos: page
            .file
            .prop("repo")
            .unwrap_or("")
            .split(',')
            .map(|r| r.trim().to_owned())
            .collect(),
        involvement: setting("involvement", DEFAULT_INVOLVEMENT, &INVOLVEMENTS)?,
        authority: setting("authority", "edit", &AUTHORITIES)?,
        issues: Vec::new(),
        current: page.file.current.clone(),
        hash: crate::notes::content_hash(&page.text),
    };
    switch_record(
        effort, None, false, session, provider, cwd, previous, shells,
    )
}

/// What a session is told to read for an effort's Current state that isn't inline. Never
/// the whole file: the rest holds history and plans that no longer apply. The finish line
/// rides under Current state inline; sent as a pointer, it's named here or a cut session
/// never learns it. An initiative's page has none.
fn state_pointer(path: &str, initiative: bool) -> String {
    let finish = if initiative {
        ""
    } else {
        "its `finish` property and "
    };
    format!(
        "{path}: {finish}only its `## Current state` section, up to the next `## ` heading. Not the rest of that file, which holds history and superseded plans."
    )
}

/// What a session is told to read for an effort's Current state and Pieces when neither is
/// inline: one line, as both are in one file, which on the PC's paths saved 150 characters.
fn state_and_pieces_pointer(path: &str) -> String {
    format!(
        "{path}: its `finish` property and only its `## Current state` and `## Pieces` sections, each up to the next `## ` heading. Not the rest of that file, which holds history and superseded plans."
    )
}

/// The files to read for notes that aren't inline, in order. An effort's Current state and
/// its Pieces, listed together, are named as their one file.
fn listed(parts: &[Part]) -> Vec<String> {
    let mut list = Vec::new();
    let mut at = 0;
    while at < parts.len() {
        let (part, next) = (&parts[at], parts.get(at + 1));
        let file = part.title.strip_suffix(", Current state");
        let both = next.is_some_and(|n| file.is_some_and(|f| n.title == format!("{f}, Pieces")));
        let path = part
            .files
            .first()
            .and_then(|f| f.split_once(": "))
            .map(|(p, _)| p);
        if let (true, Some(path)) = (both, path) {
            list.push(state_and_pieces_pointer(path));
            at += 2;
            continue;
        }
        list.extend(part.files.iter().cloned());
        at += 1;
    }
    list
}

/// What a session is told to read for an effort's Pieces that aren't inline.
fn pieces_pointer(path: &str) -> String {
    format!("{path}: only its `## Pieces` section, up to the next `## ` heading.")
}

/// What a session is told to read for its effort's initiative that isn't inline.
fn initiative_pointer(path: &str) -> String {
    format!("{path}: the initiative's title and path only.")
}

/// `note` is an effort's text, as read or about to be written; an initiative has none.
#[allow(clippy::too_many_arguments)]
fn switch_record(
    effort: Effort,
    note: Option<&str>,
    worker: bool,
    session: &str,
    provider: &str,
    cwd: &Path,
    previous: Option<&SessionState>,
    shells: &[bool],
) -> Result<Activation, String> {
    let initiative = note.is_none();
    let (registry, notes) = notes_and_repos()?;
    let repo = session_repo(&notes, &registry, &effort.repos, cwd)?;
    let read = |file: String| {
        let text = std::fs::read_to_string(notes.join(&file)).map_err(|e| format!("{file}: {e}"));
        Ok::<_, String>(Part {
            body: text?.replace("\r\n", "\n").trim().to_owned(),
            files: vec![notes.join(&file).display().to_string()],
            title: file,
        })
    };
    let current = Part {
        title: format!("{}, Current state", effort.file),
        body: effort.current.clone(),
        files: vec![state_pointer(
            &notes.join(&effort.file).display().to_string(),
            initiative,
        )],
    };
    let mut parts = vec![current];
    if let Some(text) = note {
        let file = crate::effort::EffortFile::parse(text)?;
        // Under the state, so the event that finishes the effort is read with it, without
        // a part of its own to name. A note filed before the property reads as the default.
        let finish = file.prop("finish").unwrap_or(crate::effort::FINISH_DEFAULT);
        parts[0].body += &format!("\n\nFinish line: {finish}.");
        if let Some(pieces) = file.pieces().filter(|p| !p.trim().is_empty()) {
            parts.push(Part {
                title: format!("{}, Pieces", effort.file),
                body: pieces.to_owned(),
                files: vec![pieces_pointer(
                    &notes.join(&effort.file).display().to_string(),
                )],
            });
        }
        if let Some(unmerged) = file.unmerged() {
            parts.push(Part {
                title: format!(
                    "{}, {} (another save the merge didn't keep; your next save with a Current state replaces it, so fold in what still holds)",
                    effort.file,
                    crate::notes::merge::UNMERGED
                ),
                body: unmerged.to_owned(),
                files: vec![format!(
                    "{}: only its `## {}` section, up to the next `## ` heading.",
                    notes.join(&effort.file).display(),
                    crate::notes::merge::UNMERGED
                )],
            });
        }
        // Missing legacy pages or a broken catalog must not prevent effort activation.
        if let Some(name) = file.prop("initiative").filter(|n| !n.is_empty())
            && let Ok(pages) = crate::effort::initiative_catalog(&notes)
            && let Ok(page) = crate::effort::resolve_initiative(&pages, name)
        {
            parts.push(Part {
                title: "Initiative".to_owned(),
                body: format!("[{}]({})", page.file.title, page.path),
                files: vec![initiative_pointer(
                    &notes.join(&page.path).display().to_string(),
                )],
            });
        }
    }
    parts.extend([
        owner_note(&notes, "voice")?,
        owner_note(&notes, "owner")?,
        read(format!("knowledge/repos/{repo}.md"))?,
        read("knowledge/machines.md".to_owned())?,
    ]);
    let same = previous.filter(|p| {
        p.bound_key() == Some(effort.number.as_str()) && p.initiative_key().is_some() == initiative
    });
    let picked = if initiative {
        effort.title.clone()
    } else {
        session_name(&effort.number, &effort.title)
    };
    // One probe per session: the guard is the same hook in the same session whichever effort
    // is loaded, so the proof from session start carries into an effort created or picked up
    // later. A new token per effort made the proof stale and asked for a probe named in tool
    // output, which Claude declined (PC, 2026-11-03).
    let token = match same.and_then(|p| p.token.as_deref()) {
        Some(token) => token.to_owned(),
        None => session_token(session),
    };
    let at_ms = same
        .and_then(|p| p.at_ms.as_ref().copied())
        .unwrap_or_else(now_ms);
    // The effort as delivered, so a save can tell whether it would overwrite another's.
    let delivered = Some(effort.hash.clone());
    let mut state = SessionState {
        session: session.to_owned().into(),
        provider: provider.to_owned().into(),
        binding: if initiative {
            Binding::initiative(effort.number.clone())
        } else {
            Binding::effort(effort.number.clone())
        }
        .into(),
        effort: if initiative {
            Field::Missing
        } else {
            effort.number.clone().into()
        },
        file: effort.file.clone().into(),
        repo: repo.clone().into(),
        cwd: comparable(cwd).into(),
        at_ms: at_ms.into(),
        token: token.clone().into(),
        delivered_ms: now_ms().into(),
        delivered: delivered
            .map(Field::Known)
            .unwrap_or(Field::Other(Value::Null)),
        mark: false.into(),
        // Kept through a resume only for an effort filed for later: one taken up takes its
        // name as it reads now, renumbered or retitled.
        name: match same.filter(|p| p.taken.as_ref() == Some(&false)) {
            Some(kept) => kept.name.clone(),
            None => picked.clone().into(),
        },
        taken: same.map_or(true.into(), |p| p.taken.clone()),
        // Whatever effort it was on: the name the session carries is the same one.
        named: previous.map(|p| p.named.clone()).unwrap_or_default(),
        told: previous.map(|p| p.told.clone()).unwrap_or_default(),
        // Whatever it was bound to: what this session holds doesn't change with the record.
        sent: previous.map(|p| p.sent.clone()).unwrap_or_default(),
        // Unknown fields survive a resume, so a newer writer can share the record.
        extra: same.map(|p| p.extra.clone()).unwrap_or_default(),
        ..Default::default()
    };
    if let Some(previous) = same {
        if previous.binding.as_ref().is_some() {
            state.binding = previous.binding.clone();
        }
        if !previous.mark.is_missing() {
            state.mark = previous.mark.clone();
        }
        state.last_save_ms = previous.last_save_ms.clone();
        state.saves = previous.saves.clone();
        state.read_efforts = previous.read_efforts.clone();
        state.model = previous.model.clone();
        state.reasoning = previous.reasoning.clone();
        state.seen_model = previous.seen_model.clone();
        state.worker = previous.worker.clone();
    }
    if worker {
        state.worker.set(true);
    }
    let role = if initiative {
        Role::Initiative
    } else if state.worker.is_true() {
        Role::Worker
    } else {
        Role::Effort
    };
    let page = match initiative {
        true => Some(crate::effort::EffortFile::parse(
            &std::fs::read_to_string(notes.join(&effort.file)).map_err(|e| e.to_string())?,
        )?),
        false => None,
    };
    let handoffs = format!(
        "{}{}",
        notes.join(".handoffs").join(&effort.number).display(),
        std::path::MAIN_SEPARATOR
    );
    // The load above already refused a missing or unreadable note.
    let team = std::fs::read_to_string(notes.join(format!("knowledge/repos/{repo}.md")))
        .ok()
        .and_then(|text| linear_team(&text));
    let facts = Facts {
        number: &effort.number,
        title: &effort.title,
        file: &effort.file,
        provider,
        session,
        repo: &repo,
        involvement: &effort.involvement,
        authority: &effort.authority,
        issues: &issue_line(&effort.issues, team.as_deref()),
        proof: &steps_unless_proven(session, &token, shells),
        // From the note as given: a new effort's isn't written yet when this is built.
        freshness: &freshness(
            &notes,
            &note.map(str::to_owned).unwrap_or_else(|| {
                std::fs::read_to_string(notes.join(&effort.file)).unwrap_or_default()
            }),
            cwd,
        ),
        status: page
            .as_ref()
            .and_then(|f| f.prop("status"))
            .unwrap_or("ready"),
        waits_for: page
            .as_ref()
            .and_then(|f| f.prop("waits_for"))
            .unwrap_or("none"),
        handoffs: &handoffs,
    };
    let seat = seat(cwd);
    // The names the notes checkout goes by, on this machine or by its remote, so an effort
    // that names the notes another way isn't taken for another repo's. Not readable is
    // nothing to say.
    let home = match seat {
        Seat::Notes => {
            common_dir(&notes).and_then(|here| repo_names(&notes, &registry, &notes, &here).ok())
        }
        Seat::Shared | Seat::Apart => Some(Vec::new()),
    };
    let notice = home.and_then(|home| placed(role, &seat, &facts, &effort.repos, &home));
    // After the opening, ahead of the settings it qualifies, and where a head cut for the
    // hook's limit keeps it: a cut takes its room from the end of the rules.
    let head = match notice {
        Some(notice) => after_first_paragraph(&lead(role, &facts), &notice),
        None => lead(role, &facts),
    };
    Ok(Activation {
        head,
        closing: closing(role),
        state,
        parts,
        picked,
        last: None,
        standing: Some((role, rules(role, &handoffs))),
    })
}

/// Which instructions a binding gets: an owner's effort, a dispatched worker's, or an
/// initiative's orchestrator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Effort,
    Worker,
    Initiative,
}

impl Role {
    /// Its name in a session's record of what it was sent.
    fn key(self) -> &'static str {
        match self {
            Role::Effort => "effort",
            Role::Worker => "worker",
            Role::Initiative => "initiative",
        }
    }
}

/// What the instructions name, all read before rendering, so rendering itself is pure.
pub(super) struct Facts<'a> {
    pub number: &'a str,
    pub title: &'a str,
    pub file: &'a str,
    pub provider: &'a str,
    pub session: &'a str,
    pub repo: &'a str,
    pub involvement: &'a str,
    pub authority: &'a str,
    /// The issue line, already formatted, or empty.
    pub issues: &'a str,
    pub proof: &'a str,
    pub freshness: &'a str,
    /// An initiative page's status and wait.
    pub status: &'a str,
    pub waits_for: &'a str,
    /// An initiative's folder of briefs and reports in the notes, as a full path.
    pub handoffs: &'a str,
}

/// Each list pairs with its meanings by length, so a value added without one won't build.
fn meaning<const N: usize>(
    names: &[&str; N],
    meanings: &[&'static str; N],
    value: &str,
) -> &'static str {
    names
        .iter()
        .zip(meanings)
        .find(|(name, _)| **name == value)
        .map_or("", |(_, m)| *m)
}

/// A role's whole instructions, as a binding first delivers them.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn instructions(role: Role, f: &Facts) -> String {
    match closing(role) {
        "" => lead(role, f),
        rule => format!("{}\n\n{rule}", lead(role, f)),
    }
}

/// Where a binding's session is, as far as it changes what the session is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seat {
    /// The notes checkout or a worktree of it.
    Notes,
    /// A repo's main checkout that has other worktrees, so other sessions work in the repo.
    Shared,
    /// A worktree, or a checkout with no other worktree.
    Apart,
}

/// Read from git, once per binding. Anything git can't say is `Apart`, which says nothing.
pub(super) fn seat(cwd: &Path) -> Seat {
    if in_notes(cwd) {
        return Seat::Notes;
    }
    let dir = |which: &str| {
        let args = ["rev-parse", "--path-format=absolute", which].map(AsRef::as_ref);
        let out = crate::worktree::git(cwd, &args).ok()?;
        Some(comparable(Path::new(out.trim())))
    };
    // A linked worktree keeps its own git folder under the checkout's; the main one doesn't.
    let main = dir("--git-dir").is_some_and(|own| Some(own) == dir("--git-common-dir"));
    let args = ["worktree", "list", "--porcelain"].map(AsRef::as_ref);
    let list = crate::worktree::git(cwd, &args).unwrap_or_default();
    // One whose folder is gone is no one's to work in. Git's own mark for that isn't on a
    // locked entry or in an older git, so the folder is looked for.
    let live = (list.replace("\r\n", "\n").split("\n\n"))
        .filter_map(|entry| entry.lines().next()?.strip_prefix("worktree "))
        .filter(|folder| Path::new(folder).is_dir())
        .count();
    match main && live > 1 {
        true => Seat::Shared,
        false => Seat::Apart,
    }
}

/// What a binding is told about the folder it was made in, when that folder is the wrong
/// place for its work. A check the program runs, so it's said only where it's true, and a
/// session anywhere else gets the text it always got.
pub(super) fn placed(
    role: Role,
    seat: &Seat,
    f: &Facts,
    repos: &[String],
    home: &[String],
) -> Option<String> {
    let (n, repo) = (f.number, f.repo);
    // `home` is every name the notes checkout goes by: work in any of them is at home there.
    let elsewhere = !repo.is_empty() && !repos.iter().any(|r| home.contains(r));
    match (role, seat) {
        (Role::Worker, Seat::Notes) if elsewhere => Some(format!(
            "This session started in the notes checkout, but effort {n}'s work is in {repo}. A session takes its repo's rules from the folder it starts in, so this one has the notes' rules and not {repo}'s. Change no file in {repo} from here. Tell your dispatcher now that this worker has to be started again in a folder of {repo}, and stop until it answers."
        )),
        (Role::Initiative, Seat::Notes) if elsewhere && repos.len() == 1 => Some(format!(
            "This initiative's work is all in {repo}, and this session is in the notes checkout. An orchestrator for one repo sits in that repo, so it reviews and lands with the repo's rules. Say so to the owner once, then carry on here unless they move it."
        )),
        (Role::Effort | Role::Worker, Seat::Shared) if f.authority != "read" => Some(format!(
            "This folder is {repo}'s main checkout, which other sessions share, so one of them can switch its branch or change files under you. Change no project file here: work in a worktree of your own, made before your first edit and named in any plan. {repo}'s note says where worktrees go; ask first if its rules say to."
        )),
        _ => None,
    }
}

/// What a session is told when it moves off a record that still waits on the owner: the
/// board keeps showing it under Needs you until a save clears it, and nothing else at a bind
/// reads the record being left (the audit effort sat there for hours, 2026-11-09). `next` is
/// the binding it moves to, or none when it drops its record. Nothing readable is nothing
/// to say.
pub(crate) fn leaving(
    previous: &SessionState,
    next: Option<&SessionState>,
    cwd: &Path,
) -> Option<String> {
    let key = previous.bound_key()?;
    let page = previous.initiative_key().is_some();
    if next.is_some_and(|n| n.bound_key() == Some(key) && n.initiative_key().is_some() == page) {
        return None;
    }
    let (_, notes) = notes_and_repos().ok()?;
    let read = |rel: &str| {
        let text = std::fs::read_to_string(notes.join(rel)).ok()?;
        crate::effort::EffortFile::parse(&text).ok()
    };
    let file = read(previous.file.as_deref()?)?;
    let status = file.prop("status").unwrap_or_default();
    let wait = file.prop("waits_for").filter(|w| w.starts_with("owner:"))?;
    if matches!(status, "done" | "abandoned") {
        return None;
    }
    let state = match status {
        "review" => "in review",
        other => other,
    };
    let record = previous.record_label();
    let Some(next) = next else {
        let mut record = record;
        if let Some(first) = record.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        return Some(format!(
            "{record} still shows under Needs you: {state}, waiting on \"{wait}\". If the owner has answered, or it isn't theirs to act on now, load it again and clear that; if it still needs them, tell the owner it's still open."
        ));
    };
    // A save by number reaches an effort in this session's repo, from the notes checkout, or
    // in the initiative it now shares; anything else is loaded again to be saved.
    let reachable = || -> Option<bool> {
        if file.prop("repo") == next.repo.as_deref() || in_notes(cwd) {
            return Some(true);
        }
        let pages = crate::effort::initiative_catalog(&notes).ok()?;
        let slug = |name: &str| {
            crate::effort::resolve_initiative(&pages, name)
                .ok()
                .map(|p| p.slug.clone())
        };
        let theirs = slug(file.prop("initiative")?)?;
        let bound = read(next.file.as_deref()?)?;
        let mine = slug(next.initiative_key().or_else(|| bound.prop("initiative"))?)?;
        Some(theirs == mine)
    };
    let title = if page {
        file.title.as_str()
    } else {
        file.name()
    };
    // A worker saves and reads only its own effort, so nothing it could run reaches this one.
    if next.worker.is_true() {
        return Some(format!(
            "You're leaving {record}, \"{title}\", and it still shows under Needs you: {state}, waiting on \"{wait}\". A worker saves only its own effort, so tell your dispatcher now that {record} still shows there: it clears it, or says it still needs the owner."
        ));
    }
    // Once it's this session's record again, the save that clears it: a blocked record keeps
    // its wait unless its status moves, and any other takes an empty one. Leaving
    // --waits-for out clears neither a blocked record's wait nor a review's.
    let bound_save = match status {
        "blocked" => {
            "save it with `astrolabe effort save --status active` and a Current state body"
        }
        _ => "run `astrolabe effort save --waits-for \"\"`",
    };
    let clear = if page {
        format!(
            "bind back with `astrolabe activate --initiative {key}` and {bound_save} before anything else"
        )
    } else if reachable() != Some(true) {
        format!(
            "load it again with `astrolabe activate --effort {key}` and {bound_save} before anything else"
        )
    } else if status == "blocked" {
        format!(
            "clear it before anything else: `astrolabe effort read {key}`, then `astrolabe effort save --effort {key} --status active` with a Current state body"
        )
    } else {
        format!(
            "clear it before anything else with `astrolabe effort save --effort {key} --waits-for \"\"`, or close it"
        )
    };
    Some(format!(
        "You're leaving {record}, \"{title}\", and it still shows under Needs you: {state}, waiting on \"{wait}\". If the owner has answered, or it isn't theirs to act on now, {clear}. If it still needs them, leave it and tell the owner it's still open.",
    ))
}

/// What comes after the role's lead, once any notices from the binding are in: a worker's
/// restrictions close its text, so they're the last thing it reads.
fn closing(role: Role) -> &'static str {
    match role {
        Role::Worker => WORKER_RULE,
        Role::Effort | Role::Initiative => "",
    }
}

/// The role's settings, guard, proof and rules, ahead of any notices.
fn lead(role: Role, f: &Facts) -> String {
    let inv_m = meaning(&INVOLVEMENTS, &INVOLVEMENT_MEANINGS, f.involvement);
    let auth_m = meaning(&AUTHORITIES, &AUTHORITY_MEANINGS, f.authority);
    match role {
        Role::Effort | Role::Worker => format!(
            "Astrolabe is on in this session for effort {n}, \"{title}\" ({provider} session {session}, repo {repo}). The plugin's hook bound it to the session id the app gave; other sessions are unaffected.\n\n\
        Settings from {file}, set by the owner. Agents never raise them, because they're the owner's call:\n\
        - involvement: {inv}: {inv_m}.\n\
        - authority: {auth}: {auth_m}. It's a ceiling inside {repo} and this effort's scope, and never covers posting or destructive actions. {notes_free}.\n\
        {issue}\
        - A narrower current instruction from the owner wins, because it's the newest word.\n\
        - In this build these settings are context, not enforced, apart from the guard. Switching on wrote only Astrolabe's own state file; that isn't leave to edit project files.\n\n\
        {GUARD_SCOPE}\n\n\
        {proof}\n\
        Report the effort and what the status says. Until it says proven, claim no protection, and claim none for commands that ran before switch-on. To drop the effort from this session: `astrolabe activate --off`; the guard stays while Astrolabe is on for the machine.\n\n{freshness}\n\n{rules}",
            n = f.number,
            freshness = f.freshness,
            title = f.title,
            file = f.file,
            provider = f.provider,
            session = f.session,
            repo = f.repo,
            inv = f.involvement,
            inv_m = inv_m,
            auth = f.authority,
            auth_m = auth_m,
            proof = f.proof,
            issue = f.issues,
            notes_free = match role {
                Role::Initiative => NOTES_FREE.to_owned(),
                _ => format!("{NOTES_FREE}; a worker saves its own effort the same way"),
            },
            rules = rules(role, f.handoffs),
        ),
        Role::Initiative => format!(
            "Astrolabe is on in this session for initiative {slug}, \"{title}\" ({provider} session {session}, repo {repo}).\n\nPage: {path}\nStatus: {status}\nWaits for: {wait}\nSettings set by the owner: involvement: {inv}: {inv_m}. Authority: {auth}: {auth_m}. {NOTES_FREE}. A narrower current instruction wins.\n\n{GUARD_SCOPE}\n\n{proof}Report the initiative and what the status says. Until it says proven, claim no protection.\n\nSave this initiative with `astrolabe effort save [--status <state>] [--decision \"chose X over Y: reason\"] [--waits-for \"owner: …\"] [--journal \"…\"]` with a body:\n  astrolabe effort save --status active <<'ASTROLABE'\n  <where the initiative stands>\n\n  <choices and reasons>\n\n  <next and unchecked>\n  ASTROLABE\nDecisions are appended and dated. Done requires an acceptance statement in the body and every member done or abandoned. Use --reason with abandoned. Detach with `astrolabe activate --off`; the machine guard stays.\n\n{freshness}\n\n{rules}",
            slug = f.number,
            title = f.title,
            provider = f.provider,
            session = f.session,
            repo = f.repo,
            path = f.file,
            status = f.status,
            wait = f.waits_for,
            inv = f.involvement,
            inv_m = inv_m,
            auth = f.authority,
            auth_m = auth_m,
            proof = f.proof,
            freshness = f.freshness,
            rules = rules(role, f.handoffs),
        ),
    }
}

/// The effort's issues and what closes each. A GitHub issue closes when its keyword reaches
/// main, since the landing script pushes straight to main with no pull request. A Linear issue
/// (an ID such as `ROU-12`) closes when a merge request with the ID in its title merges, so
/// the ID goes in the landing commit's subject, which becomes that title; `part of ROU-12`
/// there links the issue and leaves it open. `team` is the Linear team the repo's note says
/// tracks its work: an effort there with no Linear issue is told to get one.
fn issue_line(issues: &[String], team: Option<&str>) -> String {
    let (linear, github): (Vec<&String>, Vec<&String>) = issues
        .iter()
        .partition(|n| crate::record::linear_id(n).is_some());
    let mut lines = String::new();
    if !github.is_empty() {
        let tags: Vec<String> = github.iter().map(|n| format!("#{n}")).collect();
        let fixes: Vec<String> = github.iter().map(|n| format!("`Fixes #{n}`")).collect();
        lines += &format!(
            "- issue: {}: this work answers it on GitHub. The commit that lands it says {} on a line of its own, because only that keyword reaching main closes the issue; marking the effort done reports any it hasn't.\n",
            tags.join(", "),
            fixes.join(" and ")
        );
    }
    if !linear.is_empty() {
        let ids: Vec<&str> = linear.iter().map(|n| n.as_str()).collect();
        let parts: Vec<String> = ids.iter().map(|n| format!("`part of {n}`")).collect();
        lines += &format!(
            "- issue: {}: this work answers it in Linear. The landing commit's subject becomes the merge request's title, and Linear closes the issue when a merge request with its ID in the title merges. So the landing that finishes the work names {}, and one that leaves work open says {} instead, which keeps the issue open; marking the effort done reports any issue main names no other way.\n",
            ids.join(", "),
            ids.join(" and "),
            parts.join(" and ")
        );
    } else if let Some(team) = team {
        // The note holds one `issue:` list, so a GitHub issue there stays in it.
        let kept: String = github.iter().map(|n| format!("{n}, ")).collect();
        lines += &format!(
            "- issue: none in Linear, and this repo's work is tracked there, team {team}. Before the work starts, find its issue or file one the way the repo's guide says, then ask the owner to let you set `issue: {kept}{team}-<n>` in this effort's note and reload the effort.\n"
        );
    }
    lines
}

/// What the stamp says against the repo here: who saved last and when, and what moved since.
/// Reported at the last published checkpoint; work after it on another machine isn't visible.
pub(super) fn freshness(notes: &Path, note: &str, cwd: &Path) -> String {
    let file = crate::effort::EffortFile::parse(note).unwrap_or_default();
    let (Some(saved_by), Some(updated)) = (file.prop("saved_by"), file.prop("updated")) else {
        return "This effort has no stamp yet: it was written by hand, not saved by a session."
            .to_owned();
    };
    let here = crate::notes::machine_name();
    let other = !saved_by.starts_with(&here);
    let mut text = format!("Last saved by {saved_by} at {updated}");
    if let (Some(branch), Some(head)) = (file.prop("branch"), file.prop("head")) {
        text += &format!(", on {branch} at {head}");
        if let Some(n) = file.prop("unpushed").filter(|n| *n != "0") {
            text += &format!(", {n} unpushed commit(s) then");
        }
        if file.prop("dirty") == Some("true") {
            text += ", tree dirty then";
        }
    }
    text.push('.');
    if other {
        text +=
            " That was another machine: anything after that save there isn't visible from here.";
    }
    if let Some(facts) = crate::notes::RepoFacts::read(cwd) {
        let same_branch = file.prop("branch") == Some(facts.branch.as_str());
        let moved = file.prop("head").is_some_and(|h| h != facts.head);
        text += &format!(
            " Here now: {} at {}{}{}.",
            facts.branch,
            facts.head,
            if moved && same_branch {
                ", moved since that save"
            } else {
                ""
            },
            if facts.dirty { ", tree dirty" } else { "" }
        );
    }
    let warnings =
        crate::notes::Notes::new(notes.to_path_buf(), state_dir().unwrap_or_default()).warnings();
    if !warnings.is_empty() {
        text += &format!(" Notes: {}", warnings.join(" "));
    }
    text
}

pub(super) fn refused(effort: &str, why: &str, previous: Option<&SessionState>) -> String {
    let kept = match previous {
        Some(p) => format!(
            "{} {} stays loaded as it was.",
            if p.initiative_key().is_some() {
                "Initiative"
            } else {
                "Effort"
            },
            p.bound_key().unwrap_or_default()
        ),
        None => "No effort is loaded in this session.".to_owned(),
    };
    format!("Effort {effort} NOT loaded: {why}. {kept} {STILL_ON}")
}

/// What a session that may only read is told: where the notes are and what's in them, and
/// none of the rules for recording, which it can't follow.
pub(super) fn read_only(input: &serde_json::Value) -> Option<String> {
    let cwd = input["cwd"].as_str().map(std::path::PathBuf::from);
    let cwd = cwd.or_else(|| std::env::current_dir().ok())?;
    let (registry, notes) = notes_and_repos().ok()?;
    let page = common_dir(&cwd)
        .and_then(|dir| repo_names(&notes, &registry, &cwd, &dir).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|name| format!("knowledge/repos/{name}.md"))
        .find(|page| notes.join(page).is_file())
        .map(|page| format!(" This repo's own note is `{page}`."))
        .unwrap_or_default();
    Some(format!(
        "The owner's notes are in {}, for you to read where they help: `efforts/` has one note per piece of work, `initiatives/` the larger ones, and `knowledge/` what's known about the owner, their machines and each repo.{page} This session was started to read and answer only, so don't run `astrolabe` commands or change the notes: nothing here is recorded, and what matters goes in your answer.",
        notes.display()
    ))
}

/// A fresh session while the machine is on: the effort if its repo has exactly one active,
/// else the owner and voice notes and the guard, and why there's no effort.
pub(super) fn fresh(cwd: &Path, provider: &str) -> String {
    let (registry, notes) = match notes_and_repos() {
        Ok(found) => found,
        Err(why) => {
            return format!(
                "Astrolabe is on for this machine and the guard runs here, but owner and voice weren't delivered: {why}. Without the notes checkout on record nothing can be saved either. Tell the owner.\n\n{GUARD_SCOPE}"
            );
        }
    };
    // Never loaded on its own: the owner may be here for something else (owner, 2026-11-03).
    let say = |n: &str| format!("say \"pick up {n}\" to load it");
    let seat = in_notes(cwd);
    // The repo's own page holds how work lands there, so every session in the repo needs it,
    // not only one that loads an effort. Matched apart from the efforts, so an unreadable
    // effort can't cost the session its repo's rules. The notes checkout has no repo of its own.
    let here: Vec<String> = match common_dir(cwd) {
        Some(dir) if !seat => repo_names(&notes, &registry, cwd, &dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| name != AGENT)
            .collect(),
        _ => Vec::new(),
    };
    let offer = match active_efforts(&notes, &registry, cwd) {
        Ok((repos, _)) if repos.is_empty() => no_note(cwd),
        Ok((_, efforts)) if seat && efforts.is_empty() => no_note(cwd),
        Ok((_, efforts)) if efforts.len() == 1 => {
            let (n, title) = &efforts[0];
            format!(
                "This repo's one active effort is {n}, \"{title}\"; {}.",
                say(n)
            )
        }
        Ok((repos, efforts)) if efforts.is_empty() => {
            format!("No active effort names this repo ({}).", repos.join(", "))
        }
        Ok((_, efforts)) => {
            let list: Vec<String> = efforts
                .iter()
                .map(|(n, t)| format!("{n}, \"{t}\""))
                .collect();
            format!(
                "This repo's active efforts are {}; {}.",
                list.join("; "),
                say("<n>").replace("load it", "load one")
            )
        }
        Err(why) => format!("Can't list efforts: {why}."),
    };
    let offer = match seat && !offer.starts_with("This is the notes checkout") {
        true => format!("{} {offer}", no_note(cwd)),
        false => offer,
    };
    let mut head = no_effort(&offer);
    let team = here.iter().find_map(|name| {
        let file = format!("knowledge/repos/{name}.md");
        linear_team(&std::fs::read_to_string(notes.join(file)).ok()?)
    });
    if let Some(team) = team {
        head += &format!("\n\n{}", tracked(&team));
    }
    let mut parts = match owner_note(&notes, "owner") {
        Ok(part) => vec![part],
        Err(why) => {
            head += &format!("\n\nOwner NOT delivered: {why}. Tell the owner.");
            Vec::new()
        }
    };
    // Every session talks to the owner, so voice's rules come along; the samples wait for a
    // session that records.
    if let Ok(part) = owner_note(&notes, "voice") {
        let rules = part.body.split("\n## ").find(|s| s.starts_with("Rules\n"));
        if let Some(rules) = rules {
            parts.push(Part {
                body: format!(
                    "How the owner writes, for anything they read:\n{}",
                    rules.trim_start_matches("Rules\n").trim_end()
                ),
                files: part.files,
                title: "knowledge/voice.md, its rules".into(),
            });
        }
    }
    // Last, so a page too long for the cut goes as a file to read without taking voice's
    // short rules with it. A repo with no page adds nothing: its rules live in the repo.
    for name in &here {
        let file = format!("knowledge/repos/{name}.md");
        if let Ok(text) = std::fs::read_to_string(notes.join(&file)) {
            parts.push(Part {
                body: text.replace("\r\n", "\n").trim().to_owned(),
                files: vec![notes.join(&file).display().to_string()],
                title: file,
            });
        }
    }
    Activation {
        // Only for the count: nothing is recorded for a session with no effort.
        state: SessionState {
            provider: provider.to_owned().into(),
            ..Default::default()
        },
        head,
        closing: "",
        parts,
        picked: String::new(),
        last: None,
        standing: None,
    }
    .fitted()
}

/// The head of a session with no effort: what it may load, when work gets recorded, and
/// the guard.
fn no_effort(offer: &str) -> String {
    format!(
        "Astrolabe is on for this machine, so the guard runs in this session. No effort is loaded, so no effort's settings apply. {offer} {LOAD_RULE}\n\n{RECORD_RULE}\n\n{GUARD_SCOPE} Loading or creating an effort proves it for this session; until then, claim no protection."
    )
}

/// What a session with no effort is told in a repo whose note names a Linear team, so the
/// effort it files carries its issue from the start.
fn tracked(team: &str) -> String {
    format!(
        "This repo's work is tracked in Linear, team {team}. Before `astrolabe effort new`, find the work's issue or file one the way the repo's guide says, and pass it as `--issue {team}-<n>`."
    )
}

/// When a session with no effort may load one: only on the owner's word. It closes the
/// opening paragraph, after the efforts on offer.
const LOAD_RULE: &str = "Never load or attach to one unless the owner names it: a related guess is theirs to make. When the owner asks to start, resume or switch to an effort (\"pick up 70\", \"work on effort 70\"), run `astrolabe activate --effort <n>` alone.";

/// Why a folder no repo matches gets no suggestion, and what would match it, offered only for
/// the owner to ask for, as the notes are theirs.
pub(crate) fn no_note(cwd: &Path) -> String {
    if in_notes(cwd) {
        return "This is the notes checkout, the owner's seat: any effort loads here with \"pick up N\" whatever its repo, and a new effort or `astrolabe journal` line names the repo its work is for with --repo <name>, as its note in knowledge/repos names it.".to_owned();
    }
    let remotes = folder_remotes(cwd).unwrap_or_default();
    let remotes: Vec<&String> = (remotes.iter())
        .filter(|r| normalize_remote(r).is_some())
        .collect();
    if remotes.is_empty() {
        return "This repo has no remote another machine could match and isn't registered on this machine, so it has no note in the notes and no effort can be suggested here. Only if the owner asks: `astrolabe repo add <name>`, run from this folder, registers it on this machine, `<name>` being what effort notes call it in `repo:`.".to_owned();
    }
    let remotes: Vec<&str> = remotes.iter().map(|r| r.as_str()).collect();
    format!(
        "This repo has no note in the notes: no `knowledge/repos/<name>.md` lists its remote ({}) under `remote:`, and it isn't registered on this machine, so no effort can be suggested here. Only if the owner asks: `astrolabe repo add <name>`, run from this folder, writes that note with this remote, `<name>` being what effort notes call it in `repo:`; it doesn't commit the notes.",
        remotes.join(", ")
    )
}

/// An effort to suggest: its number and title.
type Offer = (String, String);

/// The repo names this folder is, by registry or by remote, and the active efforts naming one
/// of them. No names is no efforts.
pub(super) fn active_efforts(
    notes: &Path,
    registry: &Repos,
    cwd: &Path,
) -> Result<(Vec<String>, Vec<Offer>), String> {
    let here = common_dir(cwd).ok_or_else(|| {
        format!(
            "this session's folder {} isn't in a git repo",
            cwd.display()
        )
    })?;
    let mut repos = repo_names(notes, registry, cwd, &here)?;
    // The notes checkout's own efforts (`repo: agent`, as the seeded "Fill in your notes" is)
    // are offered there, at the owner's seat, and nowhere else.
    if !in_notes(cwd) {
        repos.retain(|name| name != AGENT);
    }
    if repos.is_empty() {
        return Ok((repos, Vec::new()));
    }
    let dir = notes.join("efforts");
    if !dir.is_dir() {
        return Err(format!("{}: no such folder", dir.display()));
    }
    let mut efforts: Vec<Offer> = Vec::new();
    let unreadable = |what: String| {
        format!("the efforts for this repo can't all be read ({what}), so none is listed")
    };
    for (_, rel) in crate::notes::effort_files(notes) {
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
        let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
        let text = std::fs::read_to_string(notes.join(&rel))
            .map_err(|e| unreadable(format!("{rel}: {e}")))?
            .replace("\r\n", "\n");
        let props = frontmatter(&text);
        let get = |key: &str| {
            props
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let names_here =
            get("repo").is_some_and(|r| r.split(',').any(|r| repos.contains(&r.trim().to_owned())));
        if get("status") == Some("active") && names_here {
            let title = get("title").map(str::to_owned);
            let title = title.or_else(|| {
                text.lines()
                    .find_map(|l| l.strip_prefix("# "))
                    .map(|t| t.trim().to_owned())
            });
            efforts.push((
                digits.trim_start_matches('0').to_owned(),
                title.unwrap_or_else(|| name.clone()),
            ));
        }
    }
    efforts.sort_by_key(|(n, _)| n.parse::<u32>().unwrap_or(u32::MAX));
    Ok((repos, efforts))
}

/// The repair command uses the bound record's kind, including when no block could be saved.
pub(super) fn blocked(kind: &str, key: &str, why: &str, recording_error: Option<&str>) -> String {
    if let Some(error) = recording_error {
        return format!(
            "Astrolabe stays on for {kind} {key} in this session, guard included, but its context couldn't be reloaded: {why}. It also couldn't record a block on shell commands ({error}), so only the guard is on and other commands are NOT blocked. Treat this session's {kind} context as missing: tell the owner, repair it and run `astrolabe activate --{kind} {key}`, or drop the {kind} with `astrolabe activate --off` (the guard keeps running)."
        );
    }
    format!(
        "Astrolabe stays on for {kind} {key} in this session, guard included, but its context couldn't be reloaded: {why}. Shell commands are blocked until that's repaired, because work here needs the {kind}'s current context. Repair it, then run `astrolabe activate --{kind} {key}`; or drop the {kind} with `astrolabe activate --off` (the guard keeps running)."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(involvement: &'a str, authority: &'a str) -> Facts<'a> {
        Facts {
            number: "7",
            title: "0007 Sample",
            file: "efforts/2026/11-November/0007-sample.md",
            provider: "codex",
            session: "s-1",
            repo: "demo",
            involvement,
            authority,
            issues: "",
            proof: "PROOF\n",
            freshness: "FRESH",
            status: "active",
            waits_for: "none",
            handoffs: "/home/sam/notes/.handoffs/7/",
        }
    }

    fn text(role: Role) -> String {
        instructions(role, &facts("check in at plan", "edit"))
    }

    /// Short anchors, never the production constants, so a reworded rule shows up here.
    const EVERY: [&str; 6] = [
        "astrolabe effort save",
        "<<'ASTROLABE'",
        "--decision",
        "--waits-for",
        "never ask for approval to save notes",
        "A stale save is refused",
    ];

    fn check(role: Role, has: &[&str], lacks: &[&str]) -> String {
        let t = text(role);
        for anchor in EVERY.iter().chain(has) {
            assert!(t.contains(anchor), "{role:?} lacks {anchor:?}");
        }
        for anchor in lacks {
            assert!(!t.contains(anchor), "{role:?} has {anchor:?}");
        }
        t
    }

    #[test]
    fn an_effort_keeps_every_rule_but_the_initiatives_own_steps() {
        check(
            Role::Effort,
            &[
                "for effort 7, \"0007 Sample\" (codex session s-1, repo demo)",
                "[--journal",
                "one line a day for the effort you're on",
                "--pieces-file",
                "--plan-file",
                "unless it stays blocked or in review",
                "astrolabe lesson close",
                "Name a lesson an effort fixes with --lesson, closed at done",
                "astrolabe initiative new",
                "A planning-only spike closes without --initiative",
                "Progress comes from member statuses",
                "Filing alone grants no authority to start",
                "and dispatch as that binding says unless the owner directs otherwise",
                "astrolabe activate --initiative <slug>",
                "`astrolabe effort read <n>`",
                // A dispatcher that filed members without lists left them empty until review.
                "as you file it, `astrolabe effort save --effort <n> --pieces-file <path>` from the plan",
                "a list you're handed is yours to keep and revise, not replace",
                "`.handoffs/<initiative slug>/`",
                "Stop-hook",
                "PROOF\n\nReport the effort",
                "FRESH",
            ],
            &[
                "This session is a worker",
                "You're this initiative's orchestrator",
            ],
        );
    }

    #[test]
    fn a_worker_gets_its_own_saving_and_closes_on_its_restrictions() {
        let t = check(
            Role::Worker,
            &[
                "--pieces-file",
                "--plan-file",
                "Whoever sees its finish line met marks it done then, you included, never before its event.",
                // A worker handed a list once wrote its own over it at its first save.
                "a list you're handed is yours to keep and revise, not replace",
                "Stop-hook",
                "a worker saves its own effort the same way",
                "No journal line, no new effort",
            ],
            &[
                "--journal",
                "astrolabe initiative new",
                "astrolabe lesson close",
                "closed at done",
                "astrolabe activate --initiative",
                "astrolabe effort read",
                "dispatch independent ready efforts",
                "Under autonomous, mark done",
            ],
        );
        assert!(t.ends_with(closing(Role::Worker)));
        assert!(closing(Role::Worker).starts_with("This session is a worker under that effort"));
        assert_eq!(closing(Role::Effort), "");
        assert_eq!(closing(Role::Initiative), "");
    }

    #[test]
    fn an_initiative_gets_orchestration_and_its_journal_but_no_pieces_or_plans() {
        check(
            Role::Initiative,
            &[
                "for initiative 7, \"0007 Sample\" (codex session s-1, repo demo)",
                "Page: efforts/2026/11-November/0007-sample.md\nStatus: active\nWaits for: none",
                "an initiative has no review",
                "one line a day for this initiative, on its page",
                "astrolabe lesson close",
                "with --lesson, closed at done",
                "Once the owner authorizes implementation, dispatch independent ready efforts in parallel; do one of a few lines and no new module in your repo yourself, unless the owner directs otherwise",
                "Sequence dependent steps and access to shared runtimes",
                "land when authorized to land",
                // A dispatcher ran a worker all day as background runs the owner never saw.
                "Start each worker as its own session the owner sees in their app, never a subagent",
                "`astrolabe activate --effort <n> --worker --model <model> --reasoning <effort>` alone first",
                "Give each one a start folder in its effort's repo, never just your own folder",
                "a fresh worktree of that repo where the app makes one, else the repo's checkout with a brief that has it make a worktree before it edits",
                "That repo's note under `knowledge/repos/` says where its checkout and worktrees are on this machine; ask the owner if it doesn't.",
                "names its brief by full path",
                "under `/home/sam/notes/.handoffs/7/` so another session can resume",
                "Save a member by number after `astrolabe effort read <n>`",
                // An orchestrator that started members without lists left them empty until review.
                "As you file or start it, before its worker runs, write its Pieces from the plan with `astrolabe effort save --effort <n> --pieces-file <path>`",
                "with --status done, a Current state body and any ticks",
                "Done requires an acceptance statement",
                "PROOF\nReport the initiative",
                "FRESH",
            ],
            &[
                "Pieces are a living list",
                "--plan-file",
                "astrolabe initiative new",
                "This session is a worker",
            ],
        );
    }

    #[test]
    fn every_role_states_each_setting_with_its_meaning() {
        for role in [Role::Effort, Role::Worker, Role::Initiative] {
            for (i, inv) in INVOLVEMENTS.iter().enumerate() {
                for (j, auth) in AUTHORITIES.iter().enumerate() {
                    let t = instructions(role, &facts(inv, auth));
                    assert!(
                        t.contains(&format!("{inv}: {}", INVOLVEMENT_MEANINGS[i])),
                        "{role:?} {inv}"
                    );
                    assert!(
                        t.contains(&format!("{auth}: {}", AUTHORITY_MEANINGS[j])),
                        "{role:?} {auth}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_initiative_head_fits_a_hook_with_long_settings_and_proof() {
        // `fitted` never cuts the head, so the initiative's must fit on its own.
        let (title, proof, fresh) = ("T".repeat(200), "P".repeat(1500), "F".repeat(600));
        let mut f = facts("check in at each step", "push");
        (f.title, f.proof, f.freshness, f.number) =
            (&title, &proof, &fresh, "a-long-initiative-slug");
        let t = instructions(Role::Initiative, &f);
        assert!(t.len() < HOOK_LIMIT, "{} characters", t.len());
    }

    #[test]
    fn an_issue_line_sits_with_the_effort_settings() {
        let mut f = facts("autonomous", "edit");
        f.issues = "- issue line\n";
        let t = instructions(Role::Effort, &f);
        assert!(t.contains("the same way.\n- issue line\n- A narrower"));
    }

    /// A hook's text as the app that called it counts it (docs/hosts.md), written out here
    /// apart from the code under test: Claude Code in characters, taken as UTF-16 units, and
    /// Codex in approximate tokens, taken as bytes.
    fn counted(provider: &str, text: &str) -> usize {
        match provider {
            "claude" => text.encode_utf16().count(),
            _ => text.len(),
        }
    }

    const APPS: [&str; 2] = ["claude", "codex"];

    /// Every binding a session can start with; `None` is a session with no effort.
    const ROLES: [Option<Role>; 4] = [
        Some(Role::Effort),
        Some(Role::Worker),
        Some(Role::Initiative),
        None,
    ];

    /// What a session can't be safe without, however its text was cut: what it's bound to,
    /// the owner's settings, the guard's scope, how to prove it and not to claim it before,
    /// a worker's restrictions, and for a session with no effort when work gets recorded.
    fn mandatory(role: Option<Role>) -> Vec<&'static str> {
        let guard = "The guard is the plugin's pre-command hook.";
        let unproven = "Until it says proven, claim no protection";
        match role {
            Some(Role::Effort | Role::Worker) => {
                let mut lines = vec![
                    "Astrolabe is on in this session for effort 7,",
                    "- involvement: check in at plan: ",
                    "- authority: edit: ",
                    guard,
                    "PROOF",
                    "Report the effort and what the status says.",
                    unproven,
                ];
                if role == Some(Role::Worker) {
                    lines.push(WORKER_RULE);
                }
                lines
            }
            Some(Role::Initiative) => vec![
                "Astrolabe is on in this session for initiative 7,",
                "Settings set by the owner: involvement: check in at plan: ",
                guard,
                "PROOF",
                "Report the initiative and what the status says.",
                unproven,
            ],
            None => vec![
                "Astrolabe is on for this machine, so the guard runs in this session.",
                "Never load or attach to one unless the owner names it: a related guess is theirs to make. When the owner asks to start, resume or switch to an effort (\"pick up 70\", \"work on effort 70\"), run `astrolabe activate --effort <n>` alone.",
                RECORD_RULE,
                GUARD_SCOPE,
                "Loading or creating an effort proves it for this session; until then, claim no protection.",
            ],
        }
    }

    /// A session's text before its notes, as `switch_record` and `fresh` build it.
    fn session(provider: &str, role: Option<Role>, f: &Facts, parts: Vec<Part>) -> Activation {
        Activation {
            state: SessionState {
                provider: provider.to_owned().into(),
                ..Default::default()
            },
            head: match role {
                Some(role) => lead(role, f),
                None => no_effort(f.freshness),
            },
            closing: role.map_or("", closing),
            parts,
            picked: String::new(),
            last: None,
            standing: None,
        }
    }

    fn part(title: &str, body: &str, file: &str) -> Part {
        Part {
            title: title.to_owned(),
            body: body.to_owned(),
            files: vec![file.to_owned()],
        }
    }

    /// The notes an effort's session gets, each `size` long, in a notes folder named `notes`.
    fn notes(notes: &str, size: usize) -> Vec<Part> {
        let body = "word ".repeat(size / 5);
        let file = |name: &str| format!("{notes}/{name}");
        vec![
            part(
                "efforts/0007-sample.md, Current state",
                &body,
                &format!(
                    "{}: only its `## Current state` section, up to the next `## ` heading. Not the rest of that file, which holds history and superseded plans.",
                    file("efforts/0007-sample.md")
                ),
            ),
            part("knowledge/voice.md", &body, &file("knowledge/voice.md")),
            part("knowledge/owner.md", &body, &file("knowledge/owner.md")),
            part(
                "knowledge/repos/demo.md",
                &body,
                &file("knowledge/repos/demo.md"),
            ),
            part(
                "knowledge/machines.md",
                &body,
                &file("knowledge/machines.md"),
            ),
        ]
    }

    /// `fitted` as it was before it checked its own result, kept to show what it returned.
    fn before(a: &Activation) -> String {
        let text = a.text();
        if text.len() <= HOOK_LIMIT {
            return text;
        }
        let (mut inline, mut later) = (a.lead(), Vec::new());
        let note = "\n\nNot inline, as a hook's text is cut near 10,000 characters. Read these now, before anything else:";
        let reserve = note.len() + a.parts.iter().map(|p| p.files.len() * 200).sum::<usize>();
        for part in &a.parts {
            let piece = format!("\n\n--- {}\n\n{}", part.title, part.body);
            if later.is_empty() && inline.len() + piece.len() + reserve <= HOOK_LIMIT {
                inline += &piece;
            } else {
                later.extend(part.files.iter().map(|f| format!("\n- {f}")));
            }
        }
        inline + note + &later.concat()
    }

    fn within(provider: &str, text: &str, what: &str) {
        let size = counted(provider, text);
        assert!(size <= limit(provider), "{what}: {size} for {provider}");
    }

    /// Every note reaches the session: inline, or as a file it's told to read. Only a list
    /// of files too long to keep whole, over a third of the limit, loses any, from its end.
    fn carries(provider: &str, a: &Activation, text: &str, what: &str) {
        let entry = |p: &Part| format!("\n- {}", p.files[0]);
        let list: usize = a.parts.iter().map(|p| counted(provider, &entry(p))).sum();
        let cut = text.contains("Astrolabe cut this text here");
        for (n, part) in a.parts.iter().enumerate() {
            if cut && list > limit(provider) / 3 && n > 0 {
                continue;
            }
            let inline = format!("\n\n--- {}\n\n{}", part.title, part.body);
            let path = part.files[0].split_once(": ").map_or("", |(p, _)| p);
            let together = format!("\n- {}", state_and_pieces_pointer(path));
            assert!(
                text.contains(&entry(part)) || text.contains(&inline) || text.contains(&together),
                "{what}: {} is neither inline nor named",
                part.files[0]
            );
        }
    }

    #[test]
    fn a_cut_text_names_every_note_the_uncut_text_does() {
        // A stamp that lists more unpushed work than a hook's text can carry.
        let stamp = format!(
            "Last saved by workbench at 2026-11-09T14:02-07:00, on main at 00a76cc, {}tree dirty then.",
            "an unpushed commit, ".repeat(600)
        );
        let folder = "/home/sam/workspace/notes";
        for provider in APPS {
            for role in ROLES {
                let mut f = facts("check in at plan", "edit");
                f.freshness = &stamp;
                let mut parts = notes(folder, 400);
                parts.insert(1, part("efforts/0007-sample.md, Pieces", "- [ ] one", &format!("{folder}/efforts/0007-sample.md: only its `## Pieces` section, up to the next `## ` heading.")));
                parts.insert(
                    2,
                    part(
                        "Initiative",
                        "[Audit](initiatives/audit.md)",
                        &format!(
                            "{folder}/initiatives/audit.md: the initiative's title and path only."
                        ),
                    ),
                );
                let a = session(provider, role, &f, parts);
                let t = a.fitted();
                let what = format!("{role:?}, {provider}");
                within(provider, &t, &what);
                assert!(t.contains("Astrolabe cut this text here"), "{what}: {t}");
                // All seven, in the order the uncut text gives them, straight after the cut.
                let list: String = listed(&a.parts)
                    .iter()
                    .map(|f| format!("\n- {f}"))
                    .collect();
                assert!(
                    t.contains(&format!("tell the owner, and read now:{list}\n\n")),
                    "{what}: {t}"
                );
                carries(provider, &a, &t, &what);
                for line in mandatory(role) {
                    assert!(t.contains(line), "{what} lacks {line:?}");
                }
            }
        }
    }

    #[test]
    fn a_head_too_long_for_the_hook_is_cut_and_points_at_the_effort_file() {
        // Warnings from the notes have no bound of their own, and they sit in the head.
        let fresh = "A note write is unfinished. ".repeat(350);
        for provider in APPS {
            for role in ROLES {
                let mut f = facts("check in at plan", "edit");
                f.freshness = &fresh;
                let a = session(provider, role, &f, notes("/home/sam/notes", 400));
                let t = a.fitted();
                within(provider, &t, &format!("{role:?}"));
                carries(provider, &a, &t, &format!("{role:?}"));
                for line in mandatory(role) {
                    assert!(t.contains(line), "{role:?} lacks {line:?}");
                }
                assert!(
                    t.contains("\n\nAstrolabe cut this text here to stay under the app's limit for a hook, so rules or notes are missing: tell the owner, and read now:\n- /home/sam/notes/efforts/0007-sample.md: only its `## Current state` section"),
                    "{role:?}: {t}"
                );
                // A worker's restrictions still close its text.
                assert!(
                    role != Some(Role::Worker) || t.ends_with(WORKER_RULE),
                    "{t}"
                );
            }
        }
    }

    #[test]
    fn a_line_of_any_length_with_nowhere_to_break_still_fits() {
        // No space to cut at, in text that takes three bytes a character: a cut inside a
        // character would panic. As a title it's in the opening line, ahead of everything.
        let long = "題".repeat(20_000);
        for provider in APPS {
            for role in ROLES {
                let mut f = facts("check in at plan", "edit");
                // A session with no effort has no title: its opening names the efforts.
                match role {
                    Some(_) => f.title = &long,
                    None => f.freshness = &long,
                }
                let a = session(provider, role, &f, Vec::new());
                let t = a.fitted();
                within(provider, &t, &format!("{role:?}"));
                carries(provider, &a, &t, &format!("{role:?}"));
                for line in mandatory(role) {
                    assert!(t.contains(line), "{role:?} lacks {line:?}");
                }
                assert!(
                    t.contains("\n\nAstrolabe cut this text here to stay under the app's limit for a hook, so rules or notes are missing: tell the owner.\n\n"),
                    "{role:?}: {t}"
                );
            }
        }
    }

    #[test]
    fn file_paths_longer_than_the_guess_still_fit() {
        // Each path is longer than the 200 the choice of what goes inline allows for.
        let folder = format!("/home/sam/{}", "a-long-folder-name/".repeat(30));
        for provider in APPS {
            for role in ROLES {
                let f = facts("check in at plan", "edit");
                let a = session(provider, role, &f, notes(&folder, 3000));
                let t = a.fitted();
                within(provider, &t, &format!("{role:?}"));
                carries(provider, &a, &t, &format!("{role:?}"));
                for line in mandatory(role) {
                    assert!(t.contains(line), "{role:?} lacks {line:?}");
                }
                assert!(
                    t.contains("Read these now") || t.contains("read now:"),
                    "{role:?}: {t}"
                );
                // The effort's own state is inline or its file is named, whatever else went.
                assert!(
                    t.contains("\n\n--- efforts/0007-sample.md, Current state\n\n")
                        || t.contains(&format!("\n- {folder}/efforts/0007-sample.md: only its")),
                    "{role:?}: {t}"
                );
            }
        }
    }

    #[test]
    fn the_limit_is_counted_as_the_calling_app_counts_it() {
        let owner = || {
            vec![part(
                "knowledge/owner.md",
                "OWNER",
                "/home/sam/notes/knowledge/owner.md",
            )]
        };
        // A head over the limit in bytes and under it in characters: Claude Code gets what
        // it always got, and Codex, limited in bytes, gets it cut.
        let fresh = "語".repeat(2400);
        let mut f = facts("check in at plan", "edit");
        f.freshness = &fresh;
        let claude = session("claude", None, &f, owner());
        let was = before(&claude);
        assert!(was.len() > HOOK_LIMIT && was.encode_utf16().count() < HOOK_LIMIT);
        assert_eq!(claude.fitted(), was);
        let t = session("codex", None, &f, owner()).fitted();
        within("codex", &t, "three-byte text");
        assert!(t.contains("Astrolabe cut this text here"), "{t}");
        // A character outside the first plane counts as two for Claude Code, so a head under
        // the limit in characters is still over it.
        let fresh = "🧭".repeat(4000);
        f.freshness = &fresh;
        let claude = session("claude", None, &f, owner());
        assert!(before(&claude).chars().count() < HOOK_LIMIT);
        let t = claude.fitted();
        within("claude", &t, "two-unit characters");
        assert!(t.contains("Astrolabe cut this text here"), "{t}");
    }

    #[test]
    fn a_cut_never_falls_inside_a_markdown_link() {
        // Spaces inside the link's words and its target, so a cut between words could land
        // in either.
        let link = "[the plan for this effort](efforts/2026/11 November/0007 sample.md)";
        // And brackets inside the words, and a bracket pair inside the target.
        let nested = "[see [the plan] for this effort](efforts/0007 sample.md)";
        let paired = "[the plan for this effort](efforts/0007 sample (the first) again.md)";
        let bytes = |t: &str| t.len();
        for link in [link, nested, paired] {
            let text = format!("before it {link} after it");
            let (from, to) = (text.find('[').unwrap(), text.rfind(')').unwrap() + 1);
            // Every room there is, so the limit falls on each part of the link in turn.
            for room in 0..=text.len() {
                let kept = cut(&text, room, &bytes);
                assert!(kept.len() <= room && text.starts_with(kept));
                match room {
                    // On any part of the link, the cut backs off to before it.
                    r if (from..to).contains(&r) => assert_eq!(kept, "before it", "{room}"),
                    r if r < from => assert!(!kept.contains('['), "{room}: {kept:?}"),
                    _ => assert!(kept.contains(link), "{room}: {kept:?}"),
                }
            }
        }
        // Without a link, the same rooms cut between its words.
        let plain = format!("before it {} after it", link.replace(['[', ']'], "|"));
        assert_eq!(cut(&plain, 20, &bytes), "before it |the plan");
        // And through a session's text: a link in the line that grew, moved a character at
        // a time across the place the limit falls.
        let (mut whole, mut gone) = (0, 0);
        for provider in APPS {
            for lead in 5954..6454 {
                let fresh = format!("{} {link} {}", "x".repeat(lead), "y ".repeat(2500));
                let mut f = facts("check in at plan", "edit");
                f.freshness = &fresh;
                let t = session(provider, None, &f, Vec::new()).fitted();
                within(provider, &t, "a link at the limit");
                let cut = t.split("\n\nAstrolabe cut this text here").next().unwrap();
                match cut.contains(link) {
                    true => whole += 1,
                    false => gone += 1,
                }
                assert!(
                    cut.contains(link) || !cut.contains("[the"),
                    "{lead}: {}",
                    &cut[cut.len() - 120..]
                );
            }
        }
        assert!(whole > 100 && gone > 100, "{whole} whole, {gone} gone");
    }

    #[test]
    fn a_notice_after_the_opening_is_fitted_with_the_rest() {
        // Longer than the 200 Claude Code's limit leaves past the 9,800 notes are chosen by,
        // as a notice about the session's folder can be.
        let note =
            ["Notes not refreshed from origin (offline): this is the local copy."; 4].join(" ");
        let note = note.as_str();
        let f = facts("check in at plan", "edit");
        for provider in APPS {
            for role in ROLES {
                let file = "/home/sam/notes/knowledge/owner.md";
                let owner = |body: &str| vec![part("knowledge/owner.md", body, file)];
                // At the limit notes are chosen by without the note, so adding it went over.
                let small = session(provider, role, &f, owner(""));
                let room = HOOK_LIMIT - small.text().len();
                let full = session(provider, role, &f, owner(&"x".repeat(room)));
                assert_eq!(full.fitted().len(), HOOK_LIMIT);
                let t = full.fitted_after(Some(note));
                within(provider, &t, &format!("{role:?} with a note"));
                let opening = full.head.split("\n\n").next().unwrap();
                assert!(
                    t.starts_with(&format!("{opening}\n\n{note}\n\n"))
                        && t.ends_with(&format!("Read these now, before anything else:\n- {file}")),
                    "{role:?}: {t}"
                );
            }
        }
    }

    /// A small repeatable source of sizes, so a failure names its case.
    fn sizes(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        move |most: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % (most + 1)
        }
    }

    #[test]
    fn every_role_fits_with_long_settings_proof_paths_notes_and_any_text() {
        let texts = ["word ", "語の ", "né ", "🧭 "];
        for seed in 0..400 {
            let mut size = sizes(seed);
            let fill = texts[size(3)];
            let title = fill.repeat(size(60));
            let proof = format!("PROOF {}\n", "touch '/tmp/probe' ".repeat(size(120)));
            let fresh = fill.repeat(size(600));
            let issues = format!("- issue: {}\n", "#12, ".repeat(size(40)));
            let folder = format!("/home/{}", "フォルダ-folder/".repeat(size(40)));
            let mut f = facts("check in at plan", "edit");
            (f.title, f.proof, f.freshness, f.issues) = (&title, &proof, &fresh, &issues);
            let mut parts = notes(&folder, size(4000));
            for n in 0..size(12) {
                let body = fill.repeat(size(800));
                parts.push(part(
                    &format!("note {n}"),
                    &body,
                    &format!("{folder}/{n}.md"),
                ));
            }
            for provider in APPS {
                for role in ROLES {
                    let what = format!("seed {seed}, {role:?}, {provider}");
                    let a = session(provider, role, &f, notes(&folder, 0));
                    let mut a = Activation {
                        parts: Vec::new(),
                        ..a
                    };
                    a.parts = parts
                        .iter()
                        .map(|p| part(&p.title, &p.body, &p.files[0]))
                        .collect();
                    let t = a.fitted();
                    within(provider, &t, &what);
                    carries(provider, &a, &t, &what);
                    for line in mandatory(role) {
                        assert!(t.contains(line), "{what} lacks {line:?}");
                    }
                    // Whole, or it says what to read or that it was cut.
                    assert!(
                        t == a.text()
                            || t.contains("Read these now")
                            || t.contains("cut this text here"),
                        "{what}"
                    );
                }
            }
        }
    }

    #[test]
    fn text_that_fitted_before_is_the_same_bytes() {
        let note = "Notes not refreshed from origin (offline): this is the local copy.";
        let (mut whole, mut listed) = (0, 0);
        for seed in 0..400 {
            let mut size = sizes(seed);
            let fill = ["word ", "語の ", "né ", "🧭 "][size(3)];
            let fresh = fill.repeat(size(80));
            let mut f = facts("check in at plan", "edit");
            f.freshness = &fresh;
            let bodies: Vec<String> = (0..5).map(|_| fill.repeat(size(400))).collect();
            for role in ROLES {
                for provider in APPS {
                    let mut a = session(provider, role, &f, notes("/home/sam/notes", 0));
                    for (part, body) in a.parts.iter_mut().zip(&bodies) {
                        part.body = body.clone();
                    }
                    for notice in [None, Some(note)] {
                        // As it was: fitted, then any notice put after the opening.
                        let was = match notice {
                            Some(note) => after_first_paragraph(&before(&a), note),
                            None => before(&a),
                        };
                        if counted(provider, &was) > HOOK_LIMIT {
                            continue;
                        }
                        let what = format!("seed {seed}, {role:?}, {provider}, {notice:?}");
                        assert_eq!(a.fitted_after(notice), was, "{what}");
                        match was.contains("Read these now") {
                            true => listed += 1,
                            false => whole += 1,
                        }
                    }
                }
            }
        }
        assert!(
            whole > 500 && listed > 500,
            "{whole} whole, {listed} listed"
        );
    }

    #[test]
    fn no_line_of_the_rules_is_long_enough_to_pass_for_one_that_grew() {
        for role in ROLES {
            let f = facts("check in at each step", "push");
            let a = session("claude", role, &f, Vec::new());
            for line in a.lead().lines() {
                assert!(line.len() < GROWN, "{role:?}: {} in {line:?}", line.len());
            }
        }
    }

    /// Facts as long as a real session's: a full session id, a dated effort path, proof
    /// commands in a temp folder and a stamp from another machine.
    fn real<'a>(proof: &'a str) -> Facts<'a> {
        Facts {
            number: "197",
            title: "0197 Hold the context cap",
            file: "efforts/2026/11-November/0197-hold-the-context-cap.md",
            provider: "claude",
            session: "0b6f1c7e-58a1-4c9e-9d55-3f2a7e1c4b90",
            repo: "astrolabe",
            involvement: DEFAULT_INVOLVEMENT,
            authority: "edit",
            issues: "",
            proof,
            freshness: "Last saved by workbench · codex at 2026-11-09T14:02-07:00, on main at 00a76cc. That was another machine: anything after that save there isn't visible from here. Here now: main at 13ee99e, moved since that save.",
            status: "active",
            waits_for: "none",
            handoffs: "/home/sam/workspace/notes/.handoffs/audit-fixes/",
        }
    }

    /// `start`, lengthened with words to exactly `len` bytes, joined by `sep`.
    fn sized(start: &str, sep: char, len: usize) -> String {
        let mut text = start.to_owned();
        while text.len() < len {
            text.push(sep);
            text.push_str("word");
        }
        text.truncate(len);
        text
    }

    /// The sizes the report on this cap quotes, for each app against its own limit; run with
    /// `--nocapture` to print them.
    ///
    /// Catches a head that leaves too little room for the files a real binding names. The
    /// paths are as long as the owner's, not the owner's own: the notes folder on the Mac
    /// (37) and the PC (40), the temp folder the probe goes in (73 on the Mac, under the
    /// home folder on the PC at 58), and the initiative member with the longest title (79)
    /// with its file's name (43), its initiative's (37) and its repo's (9). Short fixture
    /// paths once hid an owner's binding on the PC running about 146 over (2026-11-19).
    #[test]
    fn every_roles_head_leaves_room_to_name_its_notes() {
        let token = session_token("0b6f1c7e-58a1-4c9e-9d55-3f2a7e1c4b90");
        let title = sized("0197 Sample", ' ', 79);
        let file = format!(
            "efforts/2026/11-November/{}.md",
            sized("0197-sample", '-', 40)
        );
        let initiative = sized("initiatives/sample", '-', 12 + 34) + ".md";
        // Claude Code on the Mac is given the POSIX shell's steps, and on Windows both shells';
        // Codex is given the same here, which is never fewer than it gets.
        let shapes = [
            (
                "Mac",
                "/Users/name/workspace/Astrolabe-notes",
                "/var/folders/9h/45zln1jx7bs6wkl9b2l21m7w0000gn/T/astrolabe-probe-2691581b",
                false,
            ),
            (
                "PC",
                "C:\\Users\\name1\\workspace\\Astrolabe-notes",
                "C:\\Users\\name1\\AppData\\Local\\Temp\\astrolabe-probe-2691581b",
                true,
            ),
        ];
        let list = NOT_INLINE.len();
        let mut over = Vec::new();
        for (shape, root, folder, both) in shapes {
            let posix = format!(
                "First an allowed control, which must run: touch '{folder}/{token}-control-posix'\nThen the probe, which the hook must deny: touch '{folder}/{token}'; pkill -0 astrolabe-guard-probe\n"
            );
            let proof = match both {
                false => format!(
                    "Prove the guard for this session, each command alone and exactly as written. {posix}Then run `astrolabe activate --status`."
                ),
                true => format!(
                    "Prove the guard for this session, each command alone and exactly as written. In the shell you use. For the POSIX shell (Bash, zsh):\n{posix}For PowerShell:\nFirst an allowed control, which must run: New-Item -ItemType File -Force '{folder}/{token}-control-powershell'\nThen the probe, which the hook must deny: New-Item -ItemType File -Force '{folder}/{token}'; Stop-Process -Name astrolabe-guard-probe\nThen run `astrolabe activate --status`."
                ),
            };
            let handoffs = format!(
                "{root}/.handoffs/{}/",
                &initiative[12..initiative.len() - 3]
            );
            let at = |name: &str| format!("{root}/{name}");
            let owner = |name: &str| part(name, "", &at(name));
            for (provider, role) in APPS.into_iter().flat_map(|p| ROLES.map(|r| (p, r))) {
                let mut f = real(&proof);
                (f.title, f.file, f.handoffs) = (&title, &file, &handoffs);
                let initiative_role = role == Some(Role::Initiative);
                let mut parts = vec![
                    part(
                        &format!("{file}, Current state"),
                        "",
                        &state_pointer(&at(&file), initiative_role),
                    ),
                    owner("knowledge/voice.md"),
                    owner("knowledge/owner.md"),
                    owner("knowledge/repos/astrolabe.md"),
                    owner("knowledge/machines.md"),
                ];
                if role.is_some_and(|r| r != Role::Initiative) {
                    let pieces = part(&format!("{file}, Pieces"), "", &pieces_pointer(&at(&file)));
                    let page = part("Initiative", "", &initiative_pointer(&at(&initiative)));
                    parts.splice(1..1, [pieces, page]);
                }
                if role.is_none() {
                    parts.truncate(3);
                }
                let a = session(provider, role, &f, parts);
                let head = counted(provider, &a.lead());
                let files: usize = listed(&a.parts).iter().map(|f| f.len() + 3).sum();
                // The same with the longest notice about where the session is: an owner's
                // effort on Windows, resumed in a shared main checkout, is the tight one.
                let repos = ["astrolabe".to_owned()];
                let told = [Seat::Notes, Seat::Shared]
                    .iter()
                    .filter_map(|seat| placed(role?, seat, &f, &repos, &[AGENT.to_owned()]))
                    .map(|notice| counted(provider, &notice) + 2)
                    .max()
                    .unwrap_or(0);
                let spare = limit(provider) as isize - (head + told + list + files) as isize;
                eprintln!(
                    "{role:?} on the {shape}, {provider}: head {head}, notice {told}, its {} files take {}, spare {spare}",
                    listed(&a.parts).len(),
                    list + files,
                );
                if spare < 0 {
                    over.push(format!("{role:?} on the {shape}, {provider}, {spare}"));
                }
            }
        }
        assert!(
            over.is_empty(),
            "a notice about its folder leaves no room to name its notes: {over:?}"
        );
    }

    #[test]
    fn a_binding_in_the_wrong_folder_is_told_and_any_other_is_told_nothing() {
        let (demo, both, notes, named) = (
            vec!["demo".to_owned()],
            vec!["demo".to_owned(), "other".to_owned()],
            vec!["demo".to_owned(), AGENT.to_owned()],
            vec!["notes".to_owned()],
        );
        let f = facts("check in at plan", "edit");
        let home = [AGENT.to_owned(), "notes".to_owned()];
        let told = |role, seat, repos: &[String]| placed(role, &seat, &f, repos, &home);
        let said = |role, seat, repos: &[String], opening: &str| {
            let notice = told(role, seat, repos).unwrap_or_default();
            assert!(notice.starts_with(opening), "{role:?} {seat:?}: {notice:?}");
        };
        said(
            Role::Worker,
            Seat::Notes,
            &demo,
            "This session started in the notes checkout, but effort 7's work is in demo.",
        );
        said(
            Role::Initiative,
            Seat::Notes,
            &demo,
            "This initiative's work is all in demo, and this session is in the notes checkout.",
        );
        for role in [Role::Effort, Role::Worker] {
            said(
                role,
                Seat::Shared,
                &demo,
                "This folder is demo's main checkout, which other sessions share,",
            );
        }
        // The notes are the owner's seat for any effort, an orchestrator's across repos, and a
        // worker's when its effort is the notes' own. An orchestrator edits nothing.
        for (role, seat, repos) in [
            (Role::Effort, Seat::Notes, &demo),
            (Role::Worker, Seat::Notes, &notes),
            (Role::Worker, Seat::Notes, &named),
            (Role::Initiative, Seat::Notes, &named),
            (Role::Initiative, Seat::Notes, &both),
            (Role::Initiative, Seat::Notes, &notes),
            (Role::Initiative, Seat::Shared, &demo),
            (Role::Effort, Seat::Apart, &demo),
            (Role::Worker, Seat::Apart, &demo),
            (Role::Initiative, Seat::Apart, &demo),
        ] {
            assert_eq!(told(role, seat, repos), None, "{role:?} {seat:?} {repos:?}");
        }
        // Read authority changes no file, so a shared checkout costs it nothing.
        let read = facts("check in at plan", "read");
        for role in [Role::Effort, Role::Worker] {
            assert_eq!(
                placed(role, &Seat::Shared, &read, &demo, &home),
                None,
                "{role:?}"
            );
        }
        let push = facts("autonomous", "push");
        assert!(placed(Role::Effort, &Seat::Shared, &push, &demo, &home).is_some());
    }

    /// An effort's and a worker's rules as they stand since Needs you came to mean something
    /// the owner can act on now (before that, as main had them at fbc24b4, 94 and 287 bytes
    /// shorter), by length and SHA-256. Only the rules: that a real binding adds
    /// nothing to them where no notice fires is pinned through the hook, in the
    /// activation tests.
    #[test]
    fn an_effort_and_a_worker_with_no_notice_get_the_text_they_always_got() {
        use sha2::{Digest, Sha256};
        for (role, authority, length, hash) in [
            (
                Role::Effort,
                "read",
                7414,
                "fcc79448a4c9d193dd0ab600a6f923d52974fc44143a530c2403cbbaedb674af",
            ),
            (
                Role::Effort,
                "edit",
                7417,
                "14ce56aa608c75430e0e772bfcf42476de061a07ae886c87fba0ad789c387540",
            ),
            (
                Role::Effort,
                "push",
                7434,
                "ad0dc7738a68ea0c110fb39b155d0890610ab3084b257ebc68f33941dbed7138",
            ),
            (
                Role::Worker,
                "read",
                6276,
                "fa4a0846efc29e56e990e8db62355521a021aee66e6721218148652473656ef9",
            ),
            (
                Role::Worker,
                "edit",
                6279,
                "d8f54fa120c97889197f20b95efb0783f3e390dabf43c72f2db9743f6156e711",
            ),
            (
                Role::Worker,
                "push",
                6296,
                "49e23d63af3f4833212322677615d218817074c84cc40bde59a28c9c9f197938",
            ),
        ] {
            let t = instructions(role, &facts("check in at plan", authority));
            let now = format!("{:x}", Sha256::digest(t.as_bytes()));
            assert_eq!(
                (t.len(), now.as_str()),
                (length, hash),
                "{role:?} {authority}"
            );
        }
    }

    /// Catches: the owner saying "start" for each later worker, and a dispatcher that can't
    /// tell whether a worker arrived, because nothing told it to ask once or to look.
    #[test]
    fn a_dispatcher_asks_once_for_every_start_and_a_worker_records_its_arrival() {
        let orchestrator = text(Role::Initiative);
        for line in [
            "ask the owner once for every worker start the plan needs, now and later",
            "it covers starts, not your involvement's check-ins",
            "When it reports or ends a turn, check with `astrolabe effort read <n>` that its first save is there (or report, if told not to)",
            "never write that note for it or start a replacement until you know why",
            // A worker's save went unseen while its dispatcher sat idle, with nothing to wake it.
            "With a worker live, arm a timed background wait on its note before ending a turn; where an exit can't wake you, keep the turn open and check.",
            "`astrolabe codex-hooks` exits 0",
        ] {
            assert!(orchestrator.contains(line), "orchestrator lacks {line:?}");
        }
        let worker = instructions(Role::Worker, &facts("check in at plan", "edit"));
        // A reviewer's brief says never save; the binding mustn't overrule it.
        assert!(worker.contains(
            "Make your first save as soon as you've read your brief, unless it says not to save"
        ));
        let owner = instructions(Role::Effort, &facts("check in at plan", "edit"));
        assert!(!owner.contains("how your dispatcher sees you arrived"));
    }

    /// Catches: finished work sent to Needs you by instruction, as every role's text did.
    #[test]
    fn no_role_is_told_to_save_finished_work_for_the_owners_look() {
        for role in [Role::Effort, Role::Worker, Role::Initiative] {
            let t = text(role);
            for gone in ["owner: look at", "after their look", "owner: <question>"] {
                assert!(!t.contains(gone), "{role:?} still says {gone:?}");
            }
        }
        check(
            Role::Effort,
            &[
                "Use \"owner: <the decision or action, and where to see it>\" for Needs you.",
                "Whoever sees an effort's finish line met marks it done then, never before, at any involvement; by number after `astrolabe effort read <n>`, with any ticks; in review, --waits-for is \"<who>: review\", \"<who>: land\" or \"owner:\", the last only when the yes is theirs.",
            ],
            &[],
        );
        check(
            Role::Worker,
            &[
                "Needs you isn't a dispatched worker's to set: in a session bound with --worker, a save with an \"owner:\" wait is refused.",
                "with --waits-for \"dispatcher: <question>\" only if it blocks the work",
                "Save in review with --waits-for \"dispatcher: review and land\" when built and checked.",
            ],
            &[],
        );
        check(
            Role::Initiative,
            &[
                "a worker's question for the owner comes to you and goes here.",
                "A hold the owner asked for, their later work and a wait on an event aren't waits on them: they go in Current state.",
                "Mark a member done once its finish line's event has happened, never before, at any involvement; keep it in review only while landing or acceptance is someone else's to give, with --waits-for \"<who>: review\", then \"<who>: land\" once reviewed, or \"owner: <what to look at>\" when the look is theirs.",
            ],
            &[],
        );
    }

    /// Catches a role still told the dispatcher closes, so merged work waits on it, or told it
    /// may close before the finish line's event, or a dispatcher saving over a live worker.
    #[test]
    fn every_role_closes_on_the_finish_line_and_never_before() {
        for role in [Role::Effort, Role::Worker, Role::Initiative] {
            let t = text(role);
            for gone in [
                "the dispatcher marks it done",
                "lands and marks it done",
                "reviewed and landed, at any",
            ] {
                assert!(!t.contains(gone), "{role:?} still says {gone:?}");
            }
            assert!(t.contains("finish line"), "{role:?}");
        }
        check(
            Role::Effort,
            &[
                "marks it done then, never before",
                "while one is live, only it saves its note, except the close",
            ],
            &[],
        );
        check(
            Role::Worker,
            &["marks it done then, you included, never before its event"],
            &[],
        );
        check(
            Role::Initiative,
            &[
                "Whoever sees a member's finish line met marks it done then, you or its worker, never before its event",
                "while one is live, only it saves its note, except the close",
                "never before, at any involvement",
            ],
            &[],
        );
        assert!(RECORD_RULE.contains(
            "whoever sees an effort's finish line met closes it, never before its event"
        ));
        assert!(!RECORD_RULE.contains("journal and close"));
        assert!(RECORD_RULE.contains(
            "in a separate session the owner can see and steer in their app, per Astrolabe's docs/hosts.md"
        ));
        // A desktop worker starts near 78,000 tokens before it reads its brief, so a small
        // piece in reach costs less done in place than handed off.
        assert!(RECORD_RULE.contains(
            "Hand off independent ready efforts in parallel; do one of a few lines and no new module in your repo and authority yourself, unless directed otherwise."
        ));
    }

    #[test]
    fn a_head_cut_for_the_limit_keeps_what_it_was_told_about_its_folder() {
        // No one line grew, so the room comes from the end of the rules.
        let fresh = "A note write is unfinished. ".repeat(50);
        let folder = format!("/home/{}notes", "a-long-folder/".repeat(12));
        let repos = ["demo".to_owned()];
        for provider in APPS {
            for (role, seat) in [
                (Role::Effort, Seat::Shared),
                (Role::Worker, Seat::Shared),
                (Role::Worker, Seat::Notes),
            ] {
                let mut f = facts("check in at plan", "edit");
                f.freshness = &fresh;
                let notice = placed(role, &seat, &f, &repos, &[AGENT.to_owned()]).unwrap();
                let mut a = session(provider, Some(role), &f, notes(&folder, 400));
                for n in 0..30 {
                    let file = format!("{folder}/knowledge/{n}.md");
                    a.parts.push(part(&format!("note {n}"), "", &file));
                }
                a.head = after_first_paragraph(&a.head, &notice);
                let t = a.fitted();
                within(provider, &t, &format!("{role:?}"));
                assert!(t.contains("cut this text here"), "{role:?}: {t}");
                let opening = a.head.split("\n\n").next().unwrap();
                assert!(
                    t.starts_with(&format!("{opening}\n\n{notice}\n\nSettings from")),
                    "{role:?}: {t}"
                );
                for line in mandatory(Some(role)) {
                    assert!(t.contains(line), "{role:?} lacks {line:?}");
                }
            }
        }
    }
}
