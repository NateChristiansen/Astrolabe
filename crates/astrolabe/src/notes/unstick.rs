//! What a sync clears or steps around by itself, so a pull that was cut short or stood in
//! the way of something here doesn't wait for the owner. Each touches only what this
//! program is sure is its own, and never discards text.
use super::{Notes, machine_name, now_ms};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The sync record's entry for ref locks a git this program stopped left behind.
const OWN_LOCKS: &str = "own-locks";

/// How old such a lock is before it's removed. Git holds one for a moment, so a file still
/// the same after this long belongs to no git that is running, one the stopped git itself
/// had started included.
const LOCK_AGE: Duration = Duration::from_secs(60);

/// The sync record's entry for the stash of an unrecorded rebase being ended here: written
/// before the rebase is dropped, gone once its files are back, so a stop between is resumed.
const OWN_STASH: &str = "own-stash";

/// The sync record's entry for hand-off files set aside for the other machine's.
pub(super) const SET_ASIDE: &str = "set-aside";

/// How long `notes status` names the files last set aside.
pub(super) const SET_ASIDE_SAID_MS: i64 = 24 * 60 * 60 * 1000;

fn millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Every `.lock` file under `dir`, as its path from there with `/` between parts.
fn locks_under(dir: &Path, rel: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let here = format!("{rel}/{name}");
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            locks_under(&entry.path(), &here, out);
        } else if name.ends_with(".lock") {
            out.push(here);
        }
    }
}

/// Whether the rebase folder `dir` is one git died in before recording what it rebases, so
/// `git rebase --abort` has nothing to go back to and changes nothing.
fn unrecorded(dir: &Path) -> bool {
    !["head-name", "orig-head", "onto"]
        .iter()
        .any(|name| dir.join(name).exists())
}

/// Whether the unrecorded rebase in `dir` is the one that died printing `said`. Git names
/// the stash it made by a short id whatever language the rest is in, and the folder holds
/// the whole one, so a rebase the owner began in the same moment isn't taken for it.
pub(super) fn died_here(dir: &Path, said: &str) -> bool {
    let id = stash_in(dir);
    unrecorded(dir)
        && !id.is_empty()
        && said
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|word| word.len() >= 7 && id.starts_with(word))
}

/// The stash a rebase folder names, or nothing.
fn stash_in(dir: &Path) -> String {
    let id = std::fs::read_to_string(dir.join("autostash")).unwrap_or_default();
    id.trim().to_owned()
}

/// Whether another program has `path` open in a way that stops git replacing it. Only
/// Windows refuses that: elsewhere an open file can be replaced under its reader.
#[cfg(windows)]
fn held_open(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 7;
    const SHARING_VIOLATION: i32 = 32;
    std::fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(SHARE_ALL)
        .open(path)
        .is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
}

#[cfg(not(windows))]
fn held_open(_: &Path) -> bool {
    false
}

/// Whether what's on disk is what a commit has at that path, nothing for nothing included.
fn holds(now: &Option<Vec<String>>, commit: Option<&String>) -> bool {
    match (now, commit) {
        (Some(ids), Some(id)) => ids.contains(id),
        (None, None) => true,
        _ => false,
    }
}

/// Tries for about two seconds, as another git can hold the index, or a scanner a file, for
/// a moment.
fn again<T>(mut step: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = step();
    for attempt in 1..5 {
        if last.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200 * attempt));
        last = step();
    }
    last
}

impl Notes {
    /// Paths a git command lists with `-z`.
    fn paths(&self, args: &[&str]) -> Result<BTreeSet<String>, String> {
        Ok((self.git(args)?.split('\0'))
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Remembers the ref locks left by a fetch or push begun at `since` that this program
    /// has just stopped. Removed later, by `clear_own_locks`.
    pub(super) fn note_own_locks(&self, since: SystemTime) {
        let Some(git_dir) = self.common_dir() else {
            return;
        };
        let mut found = Vec::new();
        locks_under(&git_dir.join("refs/remotes"), "refs/remotes", &mut found);
        let mut left: Vec<Value> = found
            .into_iter()
            .filter_map(|path| {
                let meta = std::fs::metadata(git_dir.join(&path)).ok()?;
                let at = millis(meta.modified().ok()?);
                (at >= millis(since)).then(|| json!({"path": path, "at_ms": at, "len": meta.len()}))
            })
            .collect();
        if left.is_empty() {
            return;
        }
        // One noted before and not yet cleared stays noted.
        if let Some(noted) = self.sync_record()[OWN_LOCKS].as_array() {
            left.extend(noted.iter().cloned());
        }
        self.set_sync(OWN_LOCKS, Value::Array(left));
    }

    /// Removes the ref locks noted above, each only while it's the very file that was left
    /// and old enough that no running git can own it. One that's gone or was written again
    /// is forgotten; one too fresh waits for the next pull.
    pub(super) fn clear_own_locks(&self) {
        let record = self.sync_record();
        let Some(noted) = record[OWN_LOCKS].as_array() else {
            return;
        };
        let Some(git_dir) = self.common_dir() else {
            return;
        };
        let mut waiting = Vec::new();
        for lock in noted {
            let rel = lock["path"].as_str().unwrap_or_default();
            if !rel.starts_with("refs/remotes/") || !rel.ends_with(".lock") || rel.contains("..") {
                continue;
            }
            let path = git_dir.join(rel);
            let same = std::fs::metadata(&path).is_ok_and(|meta| {
                meta.modified()
                    .is_ok_and(|at| Some(millis(at)) == lock["at_ms"].as_i64())
                    && Some(meta.len()) == lock["len"].as_u64()
            });
            if !same {
                continue;
            }
            let age = now_ms() - lock["at_ms"].as_i64().unwrap_or(i64::MAX);
            if age < LOCK_AGE.as_millis() as i64 || std::fs::remove_file(&path).is_err() {
                waiting.push(lock.clone());
            }
        }
        if waiting.is_empty() {
            self.clear_sync(OWN_LOCKS);
        } else {
            self.set_sync(OWN_LOCKS, Value::Array(waiting));
        }
    }

    /// Where git keeps this checkout's refs, which a linked worktree shares with its main.
    fn common_dir(&self) -> Option<PathBuf> {
        let dir = self.git(&["rev-parse", "--git-common-dir"]).ok()?;
        Some(self.root.join(dir.trim()))
    }

    /// A file the coming rebase has to replace that another program holds open, which git
    /// would die on partway: the ones the two sides differ in, and the hand edits it stashes.
    pub(super) fn held_in_the_way(&self) -> Option<String> {
        if !cfg!(windows) {
            return None;
        }
        let list = |against: &[&str]| {
            let mut args = vec!["diff", "--name-only", "-z", "--no-renames"];
            args.extend(against);
            self.paths(&args).unwrap_or_default()
        };
        let mut touched = list(&["HEAD", "@{upstream}", "--"]);
        touched.extend(list(&["HEAD", "--"]));
        touched
            .into_iter()
            .find(|path| held_open(&self.root.join(path)))
    }

    /// Whether a merge, pick or revert is being resolved in the checkout.
    pub(super) fn mid_merge(&self) -> bool {
        self.git_dir().is_ok_and(|dir| {
            ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"]
                .iter()
                .any(|name| dir.join(name).exists())
        }) || self
            .git(&["ls-files", "--unmerged"])
            .is_ok_and(|files| !files.trim().is_empty())
    }

    /// The files that differ from the last commit, staged or not.
    pub(super) fn edited(&self) -> BTreeSet<String> {
        self.paths(&["diff", "--name-only", "-z", "--no-renames", "HEAD", "--"])
            .unwrap_or_default()
    }

    /// Ends the rebase in `dir`: back to where it began, or, when git died before recording
    /// that, by dropping its state and putting back the hand edits it had stashed.
    pub(super) fn end_rebase(&self, dir: &Path) -> Result<(), String> {
        if !unrecorded(dir) {
            return self.git(&["rebase", "--abort"]).map(drop);
        }
        let id = stash_in(dir);
        let mut kept = false;
        if !id.is_empty() {
            // Git keeps the stash in the list as it drops the rebase, and can fail on the
            // folder after that: then only what's left of the folder is removed.
            // One seen there before and gone since was used by the owner: not kept again.
            kept = self.place(&id)?.is_some() || self.own_stash() == Some((id.clone(), true));
            self.note_own_stash(&id, kept)?;
        }
        if !kept && (!id.is_empty() || self.own_stash().is_none()) {
            let quit = self.git(&["rebase", "--quit"]);
            if !id.is_empty() && self.place(&id)?.is_some() {
                self.note_own_stash(&id, true)?;
            }
            quit?;
        }
        if dir.exists() {
            for name in ["autostash", super::sync::OWN_MARK] {
                let _ = std::fs::remove_file(dir.join(name));
            }
            std::fs::remove_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        self.finish_put_back();
        Ok(())
    }

    /// Whether `dir` is what's left of a rebase this program was dropping, its mark gone.
    pub(super) fn own_leftover(&self, dir: &Path) -> bool {
        let id = stash_in(dir);
        unrecorded(dir) && (self.own_stash()).is_some_and(|(own, _)| id.is_empty() || id == own)
    }

    /// The stash of a rebase being ended here, and whether it has been in the list.
    fn own_stash(&self) -> Option<(String, bool)> {
        let own = &self.sync_record()[OWN_STASH];
        let listed = own["listed"].as_bool().unwrap_or(false);
        Some((own["id"].as_str()?.to_owned(), listed))
    }

    /// Writes that down, and fails if it didn't last: without it nothing would put the
    /// stash back after the rebase is dropped.
    fn note_own_stash(&self, id: &str, listed: bool) -> Result<(), String> {
        self.set_sync(OWN_STASH, json!({"id": id, "listed": listed}));
        match self.own_stash() == Some((id.to_owned(), listed)) {
            true => Ok(()),
            false => Err("the sync record couldn't be written".to_owned()),
        }
    }

    /// Puts back the stash of a rebase this program dropped, if that's still to do.
    pub(super) fn finish_put_back(&self) {
        let Some((id, listed)) = self.own_stash() else {
            return;
        };
        if !matches!(self.rebase_dir(), Ok(None)) {
            return;
        }
        match self.place(&id) {
            // It was there and is gone: the owner dealt with it.
            Ok(None) if listed => {}
            Ok(None) => {
                if self
                    .git(&["stash", "store", "-m", "autostash", &id])
                    .is_err()
                    || self.note_own_stash(&id, true).is_err()
                {
                    return;
                }
                return self.finish_put_back();
            }
            Ok(Some(_)) => match again(|| self.put_back(&id)) {
                Ok(since) if since.is_empty() => {}
                Ok(since) => self.name_stash(&id, &since),
                // Git or a held file stopped it: named, and tried again by the next pull.
                Err(files) => return self.name_stash(&id, &files),
            },
            Err(_) => return,
        }
        self.clear_sync(OWN_STASH);
    }

    /// A stash's place in the list, by its id.
    fn place(&self, id: &str) -> Result<Option<String>, String> {
        Ok((self.git(&["stash", "list", "--format=%gd %H"])?.lines())
            .find_map(|l| l.strip_suffix(id).map(|p| p.trim().to_owned())))
    }

    /// Adds a stash that stays in the list to the ones `notes status` names.
    fn name_stash(&self, id: &str, files: &str) {
        let mut kept = self.sync_record()["stash"]["why"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if kept.lines().any(|l| l.starts_with(id)) {
            return;
        }
        if !kept.is_empty() {
            kept.push('\n');
        }
        kept.push_str(&format!("{id} {files}"));
        self.record_sync("stash", &kept);
    }

    /// Every file of a commit with its content's id.
    fn tree(&self, commit: &str) -> Result<BTreeMap<String, String>, String> {
        Ok((self.git(&["ls-tree", "-r", "-z", commit])?.split('\0'))
            .filter_map(|line| {
                let (meta, path) = line.split_once('\t')?;
                Some((path.to_owned(), meta.split(' ').nth(2)?.to_owned()))
            })
            .collect())
    }

    /// What is on disk at each path now: nothing for a path that isn't there, else the ids
    /// git could have stored it under, none of them for anything but a plain file. Two for
    /// a file, as git converts line endings on the way in except for one committed with
    /// its own.
    fn on_disk<'a>(
        &self,
        paths: impl Iterator<Item = &'a String>,
    ) -> Result<BTreeMap<String, Option<Vec<String>>>, String> {
        let mut found = BTreeMap::new();
        let mut files = Vec::new();
        for path in paths {
            match std::fs::symlink_metadata(self.root.join(path)) {
                Ok(meta) if meta.is_file() => files.push(path.as_str()),
                Ok(_) => drop(found.insert(path.clone(), Some(Vec::new()))),
                Err(_) => drop(found.insert(path.clone(), None)),
            }
        }
        for some in files.chunks(50) {
            for how in [
                &["hash-object", "--"][..],
                &["hash-object", "--no-filters", "--"],
            ] {
                let ids = self.git(&[how, some].concat())?;
                let ids: Vec<&str> = ids.lines().collect();
                if ids.len() != some.len() {
                    return Err("git didn't say what every file holds".to_owned());
                }
                for (path, id) in some.iter().zip(ids) {
                    found
                        .entry(path.to_string())
                        .or_insert(Some(Vec::new()))
                        .get_or_insert_default()
                        .push(id.to_owned());
                }
            }
        }
        Ok(found)
    }

    /// Puts a stash's files back where a reset that died partway had undone them: each one
    /// that holds exactly what the commit it was stashed on has. One that is neither so nor
    /// as stashed was written since, and stays; so does everything once a commit was made
    /// since, as what looks undone may be what it chose. Drops the stash when every file is
    /// as it holds them, and otherwise answers with the files that aren't. An error names
    /// what couldn't be put back yet.
    fn put_back(&self, id: &str) -> Result<String, String> {
        let base = format!("{id}^1");
        let unread = |_| "its files couldn't be compared yet".to_owned();
        let (was, held) = (
            self.tree(&base).map_err(unread)?,
            self.tree(id).map_err(unread)?,
        );
        let paths: BTreeSet<&String> = (was.keys().chain(held.keys()))
            .filter(|p| was.get(*p) != held.get(*p))
            .collect();
        let now = self.on_disk(paths.into_iter()).map_err(unread)?;
        let mut out = now;
        out.retain(|p, now| !holds(now, held.get(p)));
        let names = |files: &mut dyn Iterator<Item = &String>| {
            files.map(String::as_str).collect::<Vec<_>>().join(", ")
        };
        let at = |rev: &str| self.git(&["rev-parse", rev]).map_err(unread);
        if at("HEAD")? != at(&base)? && !out.is_empty() {
            return Ok(names(&mut out.keys()));
        }
        let stopped = names(&mut out.keys());
        let (undone, since): (Vec<&String>, Vec<&String>) =
            out.keys().partition(|p| holds(&out[*p], was.get(*p)));
        let (write, gone): (Vec<&str>, Vec<&str>) = (undone.iter())
            .map(|p| p.as_str())
            .partition(|p| held.contains_key(*p));
        // Taken away by hand and brought back by the reset, exactly as committed. First, as
        // a folder can stand in its place in the stash.
        for path in gone {
            std::fs::remove_file(self.root.join(path)).map_err(|_| stopped.clone())?;
        }
        if !write.is_empty() {
            self.restore(id, &write).map_err(|_| stopped.clone())?;
        }
        if since.is_empty()
            && let Some(place) = self.place(id).map_err(unread)?
        {
            self.git(&["stash", "drop", "--quiet", &place])
                .map_err(|_| "all back in the files".to_owned())?;
        }
        Ok(names(&mut since.into_iter()))
    }

    /// Sets back the files a rebase had already changed when it couldn't leave the commit
    /// `before`, then puts back the hand edits it had stashed. A stash that won't go back
    /// is named, whatever else failed.
    pub(super) fn undo_half_checkout(
        &self,
        before: &str,
        onto: &str,
        edited: &BTreeSet<String>,
        stashes: &[String],
    ) -> Result<(), String> {
        let stashed =
            (self.stashes().iter()).any(|l| !stashes.contains(l) && l.ends_with(" autostash"));
        let undone = again(|| self.set_back(before.trim(), onto.trim(), edited, stashed));
        let kept = match stashed {
            true => self.keep_stash(stashes),
            false => Ok(()),
        };
        undone.and(kept)
    }

    /// The files holding exactly what `onto` has, set to what `before` has. Without this a
    /// save would commit them as if someone had deleted or edited them here. Files in
    /// `edited` differed before the rebase and stay, unless git's stash holds them.
    fn set_back(
        &self,
        before: &str,
        onto: &str,
        edited: &BTreeSet<String>,
        stashed: bool,
    ) -> Result<(), String> {
        if self.git(&["rev-parse", "HEAD"])?.trim() != before {
            return Ok(());
        }
        let (was, incoming) = (self.tree(before)?, self.tree(onto)?);
        // By letters alone: a Mac or Windows disk holds one file for names that differ
        // only in case, so a file renamed that way is both the old one and the new.
        let plain = |p: &String| p.to_lowercase();
        let edited: BTreeSet<String> = edited.iter().map(plain).collect();
        let ours = |p: &&String| stashed || !edited.contains(&plain(p));
        let differ = |p: &&String| was.get(*p) != incoming.get(*p);
        let new = (incoming.keys()).filter(|p| !was.contains_key(*p));
        for (path, now) in self.on_disk(new.filter(ours))? {
            if now.is_some() && holds(&now, incoming.get(&path)) {
                std::fs::remove_file(self.root.join(&path)).map_err(|e| format!("{path}: {e}"))?;
                // And the folders git made for it, as one can stand where a file was. A
                // folder with anything left in it isn't removed.
                for folder in Path::new(&path).ancestors().skip(1) {
                    if folder.as_os_str().is_empty()
                        || std::fs::remove_dir(self.root.join(folder)).is_err()
                    {
                        break;
                    }
                }
            }
        }
        // Looked at after that, so an old name the removal took away is missing here.
        let old = self.on_disk(was.keys().filter(differ).filter(ours))?;
        let half: Vec<&str> = (old.iter())
            .filter(|(p, now)| now.is_none() || holds(now, incoming.get(*p)))
            .map(|(p, _)| p.as_str())
            .collect();
        // From the index, which git left as it was: that needs no lock on it, so another
        // git at work can't stop this between the two steps.
        for some in half.chunks(50) {
            self.git(&[&["checkout-index", "--force", "--"][..], some].concat())?;
        }
        Ok(())
    }

    /// Sets the named files to what `source` has, in the tree only. The paths go through a
    /// file, since a command line on Windows holds only so many.
    fn restore(&self, source: &str, paths: &[&str]) -> Result<(), String> {
        let list = self
            .state
            .join(format!("restore-{}.paths", std::process::id()));
        std::fs::write(&list, paths.join("\0")).map_err(|e| format!("{}: {e}", list.display()))?;
        let done = self.git(&[
            "--literal-pathspecs",
            "restore",
            "--worktree",
            &format!("--source={source}"),
            &format!("--pathspec-from-file={}", list.display()),
            "--pathspec-file-nul",
        ]);
        let _ = std::fs::remove_file(&list);
        done.map(drop)
    }

    /// Renames untracked hand-off files so the other machine's of the same names can come
    /// in, and says so in `notes status`. Both stay: `report.md` becomes
    /// `report.<this machine>-copy.md`.
    pub(super) fn set_aside(&self, paths: &[&str]) -> Result<(), String> {
        let machine: String = machine_name()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        // The ones status still names stay named.
        let record = self.sync_record();
        let mut named: Vec<String> = Vec::new();
        if record[SET_ASIDE]["at_ms"].as_i64().unwrap_or(0) + SET_ASIDE_SAID_MS > now_ms() {
            named.extend(record[SET_ASIDE]["why"].as_str().map(str::to_owned));
        }
        for path in paths {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let (stem, ext) = match name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
                _ => (name, String::new()),
            };
            let copy = (1..)
                .map(|n| match n {
                    1 => format!("{folder}/{stem}.{machine}-copy{ext}"),
                    n => format!("{folder}/{stem}.{machine}-copy-{n}{ext}"),
                })
                .find(|rel| std::fs::symlink_metadata(self.root.join(rel)).is_err())
                .unwrap_or_default();
            std::fs::rename(self.root.join(path), self.root.join(&copy))
                .map_err(|e| format!("{path}: {e}"))?;
            named.push(copy);
            // One at a time: a later one that fails leaves the earlier ones renamed.
            self.record_sync(SET_ASIDE, &named.join(", "));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Notes, OWN_LOCKS, died_here};
    use std::time::{Duration, SystemTime};

    fn folder(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("astrolabe-unstick-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Only the folder of the rebase that died here, known by the stash it named, and only
    /// one git recorded nothing in: any other may be the owner's.
    #[test]
    fn an_unrecorded_rebase_is_known_by_the_stash_it_named() {
        let dir = folder("died");
        let why = "Created autostash: d16cf1c\nfatal: could not reset --hard";
        assert!(!died_here(&dir, why), "no stash there");
        std::fs::write(dir.join("autostash"), "d16cf1c13b734d17a2bd\n").unwrap();
        assert!(died_here(&dir, why));
        assert!(!died_here(&dir, "Created autostash: 30a6510"));
        assert!(!died_here(&dir, "error: d1"), "too short to be an id");
        std::fs::write(dir.join("head-name"), "refs/heads/main\n").unwrap();
        assert!(!died_here(&dir, why), "git can abort this one");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A lock that was there before the stopped git began is another's, and isn't noted.
    #[test]
    fn only_locks_made_while_the_stopped_git_ran_are_noted() {
        let dir = folder("locks");
        let root = dir.join("notes");
        std::fs::create_dir_all(&root).unwrap();
        let made = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(made.success());
        let refs = root.join(".git/refs/remotes/origin");
        std::fs::create_dir_all(&refs).unwrap();
        let since = SystemTime::now() - Duration::from_secs(15);
        for (name, ago) in [("main.lock", 3), ("theirs.lock", 30)] {
            std::fs::write(refs.join(name), "1").unwrap();
            let file = std::fs::File::options()
                .write(true)
                .open(refs.join(name))
                .unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(ago))
                .unwrap();
        }
        let notes = Notes::new(root, dir.join("state"));
        notes.note_own_locks(since);
        let noted = notes.sync_record()[OWN_LOCKS].clone();
        let noted = noted.as_array().unwrap();
        assert_eq!(noted.len(), 1, "{noted:?}");
        assert_eq!(noted[0]["path"], "refs/remotes/origin/main.lock");
        let _ = std::fs::remove_dir_all(dir);
    }
}
