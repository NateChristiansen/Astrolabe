//! Writes to the notes checkout: effort files, the journal, commits and pushes. One writer per
//! machine: every mutation runs inside this process under an advisory lock in the state
//! folder, because two sessions share one Git index. The OS releases the lock when the
//! process ends; no stale timeout can evict a live writer. Each write is first planned whole as an `Op` and saved as an intent file, then
//! applied idempotently, so a crash between steps leaves an intent the next lock holder
//! finishes from what's on disk, and a retry of the same command doesn't commit twice.
use chrono::{Local, NaiveDate};
use fs4::fs_std::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Back off after a network timeout so later hooks do not pay the same delay repeatedly.
const BACKOFF_MS: i64 = 5 * 60 * 1000;
const INTENTS: &str = "ops";
/// Touched when a detached sync is asked for; its mtime throttles the Stop hook's asks.
const ASKED: &str = "sync-asked";
const SYNC: &str = "sync.json";
const LOCK: &str = "notes.lock";
/// Held shared by every writer while it waits for the notes lock and holds it, and
/// exclusively by a sync for the moment it takes the notes lock: a sync, which can wait,
/// goes only when no writer is waiting. Every save starts a sync, and with those taking
/// turns with the saves, half of 24 saves at once on one machine were refused for time
/// (2026-11-18).
const WRITERS: &str = "writers.lock";
/// Held by the one sync waiting for the notes lock. A sync that finds it held has nothing
/// to do: the waiting one pushes every commit made before it gets the lock.
const QUEUED: &str = "sync-queued.lock";
/// A finished intent or a ticket older than this no longer explains a plain command.
pub const RECENT_MS: i64 = 60_000;
/// How long after a write was first attempted the same command is taken for its retry, when
/// the attempt's own hook never answered: time for a session to read the denial, look at
/// `notes status` and run the command again.
pub const RETRY_MS: i64 = 5 * 60_000;
/// What a write finished by a later run has for a result: the reply it would have had was
/// never made.
pub const RECOVERED: &str =
    "Finished by a later run: this write landed; the reply for it was lost.";
/// Text checks out with LF everywhere, whatever the machine's `core.autocrlf` says.
pub const EOL_RULE: &str = "* text=auto eol=lf\n";

/// The notes checkout and the state folder its lock and intents live in.
pub struct Notes {
    pub root: PathBuf,
    pub state: PathBuf,
    changed: std::sync::atomic::AtomicBool,
}

/// Held while writing. Dropped, the lock is released; killed, the OS releases it. A writer
/// also holds its share of `WRITERS`, when it got one.
pub struct Held(#[allow(dead_code)] File, #[allow(dead_code)] Option<File>);

/// A save waiting its turn for the notes lock, holding its share of `WRITERS` while it does.
pub struct Waiting(#[allow(dead_code)] Option<File>);

/// How long a save in a hook waits for the notes lock before it waits its turn instead.
const TURN_AFTER: std::time::Duration = std::time::Duration::from_millis(200);

/// A planned write, applied whole and idempotently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    /// Two ordered lesson commits, recovered through the same intent as a save.
    #[serde(default)]
    pub lesson_close: Option<LessonClose>,
    /// Lessons a done save closes after its own commit, each in the same two commits
    /// `lesson close` makes, keyed by its place in this list.
    #[serde(default)]
    pub lesson_closes: Vec<LessonClose>,
    /// A reply only advances the matching delivery checkpoint, preserving intervening
    /// session edits. Persist the expected time so recovery follows the same rule.
    #[serde(default)]
    pub reply_after_ms: Option<i64>,
    /// Random, minted by the hook; reused for a retry of the same tool call.
    pub key: String,
    /// Relative path and full text, replaced whole.
    pub files: Vec<(String, String)>,
    /// Old path to remove, new path to write: a renumber.
    pub renames: Vec<(String, String)>,
    pub journal: Vec<JournalLine>,
    pub message: String,
    /// The effort file's hash as delivered to the session, for the stale-save check at sync.
    pub base: Option<String>,
    /// Session state files to write once the notes are committed.
    #[serde(default)]
    pub states: Vec<(PathBuf, Value)>,
    /// Set once the notes commit landed, so a rerun writes no file again: a newer save may
    /// have landed since.
    #[serde(default)]
    pub committed: bool,
    /// The command this op answers, so the plain command can find it.
    #[serde(default)]
    pub digest: Option<String>,
    /// What the hook showed, kept until the ticket exists, then the intent goes.
    #[serde(default)]
    pub result: Option<String>,
    /// The folder the command ran in, with the digest.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The session whose command this answers, so its retry is told from another
    /// session's command with the same words.
    #[serde(default)]
    pub session: Option<String>,
    /// The record that session is on once this write lands, as `SessionState::record_label`
    /// names it; None for a session on none. The same words after the session moved to
    /// another record are a request about that one.
    #[serde(default)]
    pub bound: Option<String>,
    /// When the command was first attempted. A retry is matched on this, never on the
    /// intent file's time, which moves whenever a later run finishes the write.
    #[serde(default)]
    pub at_ms: Option<i64>,
    /// The hand-off files a save owns, committed with it when they changed.
    #[serde(default)]
    pub handoffs: Option<Handoffs>,
    /// Planned without the notes lock by a save that found another writer holding it, and
    /// committed by whoever holds the lock next, only if its note still reads as it did
    /// when planned (`base`). One that doesn't is left out, with `QUEUED_STALE` for result.
    #[serde(default)]
    pub queued: bool,
    /// What the commit said about hand-off files, for a queued save's reply: whoever
    /// committed it, its own session is the one told.
    #[serde(default)]
    pub noted: Vec<String>,
}

/// The result of a queued save left out because its note changed while it waited.
pub const QUEUED_STALE: &str = "Effort NOT saved: it changed while this save waited its turn behind other saves on this machine, so nothing was written. Save again: that save's reply shows the effort as it is now.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonClose {
    pub path: String,
    pub original: String,
    pub disposed: String,
}

/// Why the notes lock wasn't taken.
enum Locked {
    /// Another process held it for all the time this hook could wait.
    Busy(std::time::Duration),
    /// Git's own index lock in the checkout was held, by no git this program left running,
    /// for all the time this hook could wait.
    Index(std::time::Duration),
    /// The lock file couldn't be opened or locked at all.
    Failed(String),
}

/// A state of the notes checkout that a pull or a write must leave alone.
pub(crate) enum Unfit {
    MidRebase,
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pull {
    Pulled,
    Offline(String),
    Diverged(String),
}

mod facts;
pub mod handoffs;
mod journal;
pub mod merge;
mod process;
pub(crate) use process::{detach, keep_stdio_here};
mod storage;
mod sync;
mod unstick;
pub use facts::RepoFacts;
pub use handoffs::Handoffs;
pub use journal::{JournalEntry, JournalLine, parse_journal, tidy_journal};

impl Notes {
    pub fn new(root: PathBuf, state: PathBuf) -> Self {
        Self {
            root,
            state,
            changed: Default::default(),
        }
    }

    /// Notes or synchronization status changed. The caller decides when to refresh views.
    pub(crate) fn take_changes(&self) -> bool {
        self.changed
            .swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    fn changed(&self) {
        self.changed
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Waits for the machine's one notes writer lock: as long as it takes outside a hook,
    /// and inside one for the share of its time a hook can wait (see `deadline`), after
    /// which the write is refused with nothing touched.
    pub fn lock(&self) -> Result<Held, String> {
        self.take_lock().map_err(Locked::said)
    }

    /// The notes lock for a save in a hook, unless another writer has it: then the save
    /// waits its turn instead (see `record::queue`), keeping its share of `WRITERS` so a
    /// sync still goes after it. Each save held the lock about 3 s on Windows, so 24 saves
    /// in a minute queued past the time their hooks had (2026-11-18).
    pub fn lock_or_wait(&self) -> Result<Result<Held, Waiting>, String> {
        let file = self.lock_file(LOCK)?;
        let share = (self.lock_file(WRITERS).ok()).filter(share_soon);
        let started = std::time::Instant::now();
        match crate::deadline::lock_within(&file, TURN_AFTER) {
            Ok(crate::deadline::Wait::Held) => (self
                .after_git_left_running(Held(file, share), started))
            .map(Ok)
            .map_err(Locked::said),
            Ok(crate::deadline::Wait::Busy(_)) => Ok(Err(Waiting(share))),
            Err(e) => Err(format!("notes lock: {e}")),
        }
    }

    fn take_lock(&self) -> Result<Held, Locked> {
        let file = self.lock_file(LOCK).map_err(Locked::Failed)?;
        // Without its share a writer still writes, only with no claim to go before a sync.
        let share = (self.lock_file(WRITERS).ok()).filter(share_soon);
        let started = std::time::Instant::now();
        match crate::deadline::lock(&file) {
            Ok(crate::deadline::Wait::Held) => {
                self.after_git_left_running(Held(file, share), started)
            }
            Ok(crate::deadline::Wait::Busy(waited)) => Err(Locked::Busy(waited)),
            Err(e) => Err(Locked::Failed(format!("notes lock: {e}"))),
        }
    }

    /// The notes lock for a sync, taken only when no writer is waiting for it. None when
    /// another sync is already waiting for it, since that one pushes what this one would.
    fn lock_for_sync(&self) -> Result<Option<Held>, String> {
        let queued = self.lock_file(QUEUED)?;
        let failed = |e: std::io::Error| format!("notes lock: {e}");
        if !FileExt::try_lock_exclusive(&queued).map_err(failed)? {
            return Ok(None);
        }
        let (writers, file) = (self.lock_file(WRITERS)?, self.lock_file(LOCK)?);
        let started = std::time::Instant::now();
        loop {
            FileExt::lock_exclusive(&writers).map_err(failed)?;
            let free = FileExt::try_lock_exclusive(&file).map_err(failed)?;
            FileExt::unlock(&writers).map_err(failed)?;
            if free {
                break;
            }
            // Held by something that isn't a writer, such as the board server's pull.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        drop(queued);
        (self.after_git_left_running(Held(file, None), started))
            .map(Some)
            .map_err(Locked::said)
    }

    /// One of the lock files in the state folder, opened.
    fn lock_file(&self, name: &str) -> Result<File, String> {
        std::fs::create_dir_all(&self.state)
            .map_err(|e| format!("{}: {e}", self.state.display()))?;
        let path = self.state.join(name);
        (File::options().create(true).truncate(false).write(true))
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The lock is this process's, but a hook that ran out of time may have left git
    /// running in the checkout, and the lock went with the hook, not with its git. The
    /// holder waits for that git as it waited for the lock, so a retry sent straight after
    /// the hook's denial finds the write finished and not git's index held against it.
    /// When the wait gives out: a hook that can see git still at work there, by its lock
    /// on the index or a rebase's folder, is told the notes are busy, as it would be of
    /// any writer, and not to end a rebase that is finishing by itself. Otherwise the holder goes on, since
    /// what's left may only be something git started that kept its input, and git itself
    /// refuses if it is still in the way. A process waits its time out once: until it
    /// finds nothing held, its later locks go on at once, so a command that takes the lock
    /// several times isn't held up each time by something that isn't ending.
    ///
    /// Git's index lock held by some other program (the owner's git, an editor's) is waited
    /// for the same way: a write that went ahead would fail at its first `git add` with its
    /// text already written, to be committed later by whoever next held the lock, after a
    /// reply that said it wasn't saved (2026-11-18). A hook still facing it is refused
    /// before anything is written.
    fn after_git_left_running(
        &self,
        held: Held,
        started: std::time::Instant,
    ) -> Result<Held, Locked> {
        static WAITED_OUT: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        let waited_out = || WAITED_OUT.load(std::sync::atomic::Ordering::Relaxed);
        let wait = match waited_out() {
            true => std::time::Duration::ZERO,
            false => crate::deadline::wait_for_git(),
        };
        let index = self.git_dir().ok().map(|dir| dir.join("index.lock"));
        let from = std::time::Instant::now();
        let mut pause = std::time::Duration::from_millis(5);
        loop {
            let ours = crate::worktree::left_running(&self.state);
            let theirs = !ours && index.as_ref().is_some_and(|lock| lock.exists());
            if !ours && !theirs {
                break;
            }
            let waited = from.elapsed();
            if waited >= wait {
                WAITED_OUT.store(true, std::sync::atomic::Ordering::Relaxed);
                if crate::deadline::in_hook() && ours && self.git_in_the_way() {
                    return Err(Locked::Busy(started.elapsed()));
                }
                if crate::deadline::in_hook() && theirs {
                    return Err(Locked::Index(waited));
                }
                return Ok(held);
            }
            crate::deadline::waiting_on_another(pause.min(wait - waited));
            pause = (pause * 2).min(std::time::Duration::from_millis(50));
        }
        // Nothing is held now: the next git a hook leaves is waited for in full.
        WAITED_OUT.store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(held)
    }

    /// Whether git is at work in the checkout by what it leaves there while it is: its
    /// lock on the index, or the folder of a rebase, which holds the index only while it
    /// replays a commit. False when where git keeps those couldn't be found out.
    pub(crate) fn git_in_the_way(&self) -> bool {
        self.git_dir().is_ok_and(|dir| {
            ["index.lock", "rebase-merge", "rebase-apply"]
                .iter()
                .any(|name| dir.join(name).exists())
        })
    }

    /// Whether git's index lock is there in the checkout.
    fn index_held(&self) -> bool {
        self.git_dir()
            .is_ok_and(|dir| dir.join("index.lock").exists())
    }

    /// Where git keeps this checkout's own state.
    fn git_dir(&self) -> Result<PathBuf, String> {
        let dot = self.root.join(".git");
        match dot.is_dir() {
            true => Ok(dot),
            // A linked worktree keeps its own elsewhere.
            false => Ok(PathBuf::from(
                self.git(&["rev-parse", "--absolute-git-dir"])?.trim(),
            )),
        }
    }

    /// The writer lock if it's free now; None while a writer holds it, or git that a hook
    /// left running is still in the checkout, so a background caller skips a turn instead
    /// of queueing behind a save.
    pub fn try_lock(&self) -> Option<Held> {
        let file = self.lock_file(LOCK).ok()?;
        let free =
            FileExt::try_lock_exclusive(&file).ok()? && !crate::worktree::left_running(&self.state);
        free.then_some(Held(file, None))
    }

    /// The folder git keeps for a rebase under way in the checkout, if there is one; an
    /// error when that couldn't be found out.
    pub(crate) fn rebase_dir(&self) -> Result<Option<PathBuf>, String> {
        let dir = self.git_dir()?;
        Ok(["rebase-merge", "rebase-apply"]
            .map(|name| dir.join(name))
            .into_iter()
            .find(|folder| folder.exists()))
    }

    /// A git call in the notes checkout, as part of a pull or a write. A hook never ends
    /// one: whether there was time for its step was decided before the step began.
    pub fn git(&self, args: &[&str]) -> Result<String, String> {
        let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        crate::worktree::git_as(crate::deadline::Git::Notes, &self.root, &args)
    }

    /// A board query outside a hook uses pipes. The write path keeps Git output
    /// in state files and cleans up older ones, which even a read would otherwise do.
    /// Inside a hook preserve its usual deadline and child process bookkeeping.
    pub(crate) fn read_git(&self, args: &[&str]) -> Result<String, String> {
        if crate::deadline::in_hook() {
            return self.git(args);
        }
        let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        crate::worktree::git(&self.root, &args)
    }

    /// Why the checkout can't take a pull or a write as it stands, if it can't: it's
    /// partway through a rebase, or off its branch. Either is the owner's to put right,
    /// so nothing is fetched, rebased or written over it. An error when that couldn't be
    /// found out.
    pub(crate) fn unfit(&self) -> Result<Option<Unfit>, String> {
        if self.rebase_dir()?.is_some() {
            return Ok(Some(Unfit::MidRebase));
        }
        match self.git(&["symbolic-ref", "--quiet", "HEAD"]) {
            Ok(_) => Ok(None),
            // Git says a detached HEAD by failing with nothing to say.
            Err(why) if why.is_empty() => Ok(Some(Unfit::Detached)),
            Err(why) => Err(why),
        }
    }

    /// What a write must not land on, checked before anything is planned or touched,
    /// and the only place a write is refused for time: past here it runs to its end. A
    /// hook with too little time left. A checkout mid-rebase or off its branch: a commit
    /// there is dropped when the rebase ends or the branch is checked out again. Files
    /// the index holds unmerged: a save can't stage those. This program only refuses: a
    /// rebase it finds is the owner's to end.
    pub(crate) fn refuse_unmerged(&self) -> Result<(), String> {
        if let Some(why) = crate::deadline::no_time_to_write() {
            return Err(why);
        }
        // A check that couldn't be run refuses too: nothing is written on a guess.
        let unchecked = |why: String| {
            format!(
                "the notes checkout couldn't be checked before writing ({why}). Nothing was written"
            )
        };
        match self.unfit() {
            Ok(None) => {}
            Ok(Some(Unfit::MidRebase)) => {
                return Err("the notes checkout is in the middle of a rebase; finish it there, or end it with `git rebase --abort`, first. Nothing was written. If that abort changes nothing, `git rebase --quit` ends it and leaves hand edits in the stash".to_owned());
            }
            Ok(Some(Unfit::Detached)) => {
                return Err("the notes checkout isn't on a branch (its HEAD is detached); check its branch out there first. Nothing was written".to_owned());
            }
            Err(why) => return Err(unchecked(why)),
        }
        let unmerged = self
            .git(&["diff", "--name-only", "--diff-filter=U"])
            .map_err(unchecked)?;
        if unmerged.trim().is_empty() {
            crate::deadline::writing();
            return Ok(());
        }
        Err(format!(
            "the notes checkout has unmerged files ({}); resolve them there first. Nothing was written",
            unmerged.trim().replace('\n', ", ")
        ))
    }

    /// The highest effort number on disk plus one.
    pub fn next_number(&self) -> u32 {
        self.numbers()
            .into_iter()
            .map(|(n, _)| n)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Every effort file as number and path from the checkout root, wherever it sits under
    /// `efforts/`: the month shelf of its creation, or the root for one from before shelves.
    pub fn numbers(&self) -> Vec<(u32, String)> {
        effort_files(&self.root)
    }

    /// Two files with one number, after a pull: the newer (by its `created` property, then
    /// name) is renumbered to the next free number. The plan for it, or None when clean.
    pub fn duplicate(&self) -> Option<(String, String, u32)> {
        let numbers = self.numbers();
        let dup = numbers.windows(2).find(|w| w[0].0 == w[1].0)?;
        let created = |rel: &str| {
            std::fs::read_to_string(self.root.join(rel))
                .ok()
                .and_then(|t| crate::effort::EffortFile::parse(&t).ok())
                .and_then(|f| f.prop("created").map(str::to_owned))
                .unwrap_or_default()
        };
        let (a, b) = (&dup[0].1, &dup[1].1);
        let newer = if created(a) > created(b) { a } else { b };
        let next = numbers.last().map_or(1, |(n, _)| n + 1);
        let (dir, name) = newer.rsplit_once('/').unwrap_or(("efforts", newer));
        let new_rel = format!(
            "{dir}/{next:04}-{}",
            name.split_once('-').map_or("x.md", |x| x.1)
        );
        Some((newer.clone(), new_rel, next))
    }

    /// Two efforts with one number after a pull: the newer is renumbered to the next free
    /// number, its title and any session bound to it follow, and a journal line says so, so
    /// earlier lines still resolve. Offline creation on two machines is why this can happen.
    pub fn fix_duplicate(&self) -> Option<String> {
        let (old_rel, new_rel, next) = self.duplicate()?;
        let text = std::fs::read_to_string(self.root.join(&old_rel)).ok()?;
        let mut file = crate::effort::EffortFile::parse(&text).ok()?;
        // A note whose header never closes is all header: it parses with no title or
        // sections, and writing it back from that would drop them. It moves as it is, its
        // number taken from its file name; its title keeps the old number and it gets no
        // decision line, since either would mean rewriting it.
        let unclosed = crate::effort::header_bounds(&text).is_some_and(|at| !at.closed());
        let old_number = if unclosed {
            let name = old_rel.rsplit('/').next().unwrap_or(&old_rel);
            name.split('-').next().and_then(|n| n.parse().ok())
        } else {
            file.number()
        }
        .unwrap_or(0);
        let before = content_hash(&text);
        let rendered = if unclosed {
            text
        } else {
            file.title = format!("{next:04} {}", file.name());
            let (day, _) = local_day_time();
            file.add_decision(&format!(
                "{day}: renumbered from {old_number:04}; that number was taken by another machine's effort first"
            ));
            file.render()
        };
        let renumbered = content_hash(&rendered);
        let key = format!("renumber-{old_number:04}-{next:04}");
        let mut files = vec![(new_rel.clone(), rendered)];
        // The renumbered effort's own journal lines follow it: the ones written by the
        // machine that saved it, which the tail names. The other machine's lines for that
        // number belong to the effort that keeps it.
        let writer = file
            .prop("saved_by")
            .and_then(|s| s.split(" · ").next())
            .unwrap_or_default()
            .to_owned();
        let (from, to) = (
            format!("<!-- {old_number:04} {writer} "),
            format!("<!-- {next:04} {writer} "),
        );
        for rel in md_files(&self.root, "journal") {
            let Ok(text) = std::fs::read_to_string(self.root.join(&rel)) else {
                continue;
            };
            if text.contains(&from) {
                files.push((rel, text.replace(&from, &to)));
            }
        }
        let mut op = Op {
            reply_after_ms: None,
            lesson_close: None,
            lesson_closes: Vec::new(),
            key: key.clone(),
            files,
            renames: vec![(old_rel.clone(), new_rel.clone())],
            journal: Vec::new(),
            message: format!("{old_number:04} renumbered to {next:04}"),
            base: None,
            states: Vec::new(),
            committed: false,
            digest: None,
            result: None,
            cwd: None,
            session: None,
            bound: None,
            at_ms: None,
            handoffs: None,
            queued: false,
            noted: Vec::new(),
        };
        // Every session bound to the old path follows, inside the same recoverable op.
        for entry in std::fs::read_dir(&self.state)
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(mut state) = serde_json::from_slice::<crate::session::SessionState>(&bytes)
            else {
                continue;
            };
            if state.file.as_deref() == Some(old_rel.as_str()) {
                state.file.set(new_rel.clone());
                state.effort.set(next.to_string());
                if let crate::session::Field::Known(crate::session::Binding::Effort {
                    key, ..
                }) = &mut state.binding
                {
                    *key = next.to_string();
                }
                // A session that has the note exactly as it stands now, just before the
                // renumber, has it as renumbered too: the renumber changes its number and
                // adds the line saying so, nothing the session wrote. So its next save isn't
                // refused as made over text it hasn't seen, whoever made the renumber: its
                // own save's pull, a sync, another session. Never otherwise: a session
                // behind the note stays behind it. The plan is always made from the note as
                // it is, since one that never began is dropped and made again.
                if state.delivered.as_deref() == Some(before.as_str()) {
                    state.delivered.set(renumbered.clone());
                    state.delivered_ms.set(now_ms());
                }
                op.states.push((path, state.to_value()));
            }
        }
        if self.apply(&op).is_err() {
            return None;
        }
        self.forget(&key);
        Some(format!("{old_number:04} renumbered to {next:04}"))
    }

    /// Lock, finish leftovers, pull: what a pickup does before reading.
    pub fn refresh(&self) -> (Vec<String>, Pull) {
        match self.take_lock() {
            Ok(_held) => {
                let leftovers = self.reconcile();
                if !leftovers.is_empty() {
                    // Nothing moves under an unfinished write.
                    return (leftovers, Pull::Offline("unfinished writes".to_owned()));
                }
                (leftovers, self.pull())
            }
            // Another session writing isn't a write of this one's that failed: the notes
            // just weren't refreshed this time.
            Err(Locked::Busy(_)) => (
                Vec::new(),
                Pull::Offline("another session held the notes".to_owned()),
            ),
            Err(Locked::Index(_)) => (Vec::new(), Pull::Offline(INDEX_HELD.to_owned())),
            Err(Locked::Failed(why)) => (vec![why], Pull::Offline("no lock".to_owned())),
        }
    }
}

/// Why a pull didn't run, when git's index lock was held by another program.
const INDEX_HELD: &str = "another git command held the notes checkout's index lock";

impl Locked {
    fn said(self) -> String {
        let seconds = crate::deadline::seconds;
        match self {
            Locked::Busy(waited) => format!(
                "the notes are busy: another session's write or a sync held them for the {} s this hook could wait, so nothing was written. Run the same command again",
                seconds(waited)
            ),
            Locked::Index(waited) => format!(
                "{INDEX_HELD} (`.git/index.lock`) for the {} s this hook could wait, so nothing was written. Run the same command again once that git is done. If this keeps happening with no git running there, a git that crashed left the file behind: tell the owner",
                seconds(waited)
            ),
            Locked::Failed(why) => why,
        }
    }
}

/// A writer's share of `WRITERS`. A sync holds it exclusively only for the moment it takes
/// the notes lock, so a share that doesn't come soon means something else holds it, and
/// the writer goes on without.
fn share_soon(writers: &File) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        match FileExt::try_lock_shared(writers) {
            Ok(true) => return true,
            Ok(false) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => return false,
        }
    }
}

pub fn hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A note's text hashed with its line endings as LF, for every delivered, base and on-disk
/// comparison: git on Windows checks text out with CRLF, which changes the bytes, not the note.
pub fn content_hash(text: &str) -> String {
    hash(&text.replace("\r\n", "\n"))
}

/// The short name of this machine, as the stamp shows it.
pub fn machine_name() -> String {
    let from_env = std::env::var("ASTROLABE_MACHINE").ok();
    let from_host = || {
        Command::new("hostname")
            .stdin(Stdio::null())
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let name = from_env
        .or_else(from_host)
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "unknown".to_owned());
    let short = name
        .trim()
        .split('.')
        .next()
        .unwrap_or("unknown")
        .to_ascii_lowercase();
    if short.is_empty() {
        "unknown".to_owned()
    } else {
        short
    }
}

/// Where an effort created on `day` (`2026-11-05`) is filed: `efforts/2026/11-November`.
/// The shelf is the month it started, which never changes, so the file never moves and
/// every link to it holds. A day that doesn't parse files at the root.
pub fn effort_dir(day: &str) -> String {
    match NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(d) => format!("efforts/{}", d.format("%Y/%m-%B")),
        Err(_) => "efforts".to_owned(),
    }
}

/// The journal's day file: `journal/2026/11-November/05-Thursday.md`.
pub fn journal_file(day: &str) -> String {
    match NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(d) => format!("journal/{}.md", d.format("%Y/%m-%B/%d-%A")),
        Err(_) => format!("journal/{day}.md"),
    }
}

/// Every `.md` under `top` in the checkout, as paths from the root with `/` between parts,
/// sorted. Folders starting with a dot are skipped, and the walk stops four levels down,
/// because the shelves are two deep and anything deeper isn't the plugin's.
pub fn md_files(root: &Path, top: &str) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, depth: u8, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let here = format!("{rel}/{name}");
            if path.is_dir() {
                if depth < 4 && !name.starts_with('.') {
                    walk(&path, &here, depth + 1, out);
                }
            } else if name.ends_with(".md") {
                out.push(here);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(top), top, 0, &mut out);
    out.sort();
    out
}

/// Every effort file as number and path from the root, in number order.
pub fn effort_files(root: &Path) -> Vec<(u32, String)> {
    let mut found: Vec<(u32, String)> = md_files(root, "efforts")
        .into_iter()
        .filter_map(|rel| {
            let name = rel.rsplit('/').next()?;
            let n = name.split('-').next()?.parse::<u32>().ok()?;
            Some((n, rel))
        })
        .collect();
    found.sort();
    found
}

/// Local day and time, in the owner's zone: a UTC date once fell on the next day.
pub fn local_day_time() -> (String, String) {
    let now = Local::now();
    (
        now.format("%Y-%m-%d").to_string(),
        now.format("%H:%M").to_string(),
    )
}

/// A save's `updated`, to the second: two saves seconds apart on two machines are ordered by
/// it when they merge.
pub fn local_stamp() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// A stamp as written now, or as older builds wrote it, to the minute.
pub fn stamp_time(stamp: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    ["%Y-%m-%dT%H:%M:%S%:z", "%Y-%m-%dT%H:%M%:z"]
        .iter()
        .find_map(|f| chrono::DateTime::parse_from_str(stamp, f).ok())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Whole or not at all: written aside, then renamed.
pub fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(fail)?;
    let aside = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&aside, text).map_err(fail)?;
    std::fs::rename(&aside, path).map_err(fail)
}
