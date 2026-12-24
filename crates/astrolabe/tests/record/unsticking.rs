//! Sync getting itself going again after what once needed the owner's hand.
use super::*;

fn plain_status(m: &Machine) -> String {
    m.run(&m.notes, &["notes", "status"], "").0
}

/// `lesson close` let go of the notes before it stored its reply, so the sync it had just
/// asked for took them, and eight closes that had landed were answered "nothing was
/// written" (2026-12-24).
#[test]
fn a_close_that_landed_is_said_even_with_a_sync_waiting_for_the_notes() {
    let world = World::new();
    let mac = world.machine("mac");
    let lesson = mac.notes.join("lessons/friction.md");
    write(&lesson, "# Friction\n\nIt cost a turn.\n");
    git(&mac.notes, &["add", "lessons/friction.md"]);
    git(&mac.notes, &["commit", "-qm", "Add lesson"]);
    let answered = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let started = std::time::Instant::now();
            // The close has written; what follows is only its reply.
            while lesson.exists() {
                assert!(started.elapsed() < std::time::Duration::from_secs(60));
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let lock = std::fs::File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(mac.state().join("notes.lock"))
                .unwrap();
            fs4::fs_std::FileExt::lock_exclusive(&lock).unwrap();
            while !answered.load(std::sync::atomic::Ordering::Relaxed)
                && started.elapsed() < std::time::Duration::from_secs(60)
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        let (out, ok) = mac.bash(
            "s",
            "astrolabe lesson close lessons/friction.md --as \"Nothing to do.\"",
        );
        answered.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(ok && out.contains("Closed lesson friction.md"), "{out}");
    });
}

fn ref_lock(m: &Machine) -> PathBuf {
    m.notes.join(".git/refs/remotes/origin/main.lock")
}

/// A lock file as a git stopped `ago` seconds back would have left it, and its stamp.
fn left_lock(m: &Machine, ago: u64) -> i64 {
    write(&ref_lock(m), "1111111111111111111111111111111111111111");
    let at = std::time::SystemTime::now() - std::time::Duration::from_secs(ago);
    let file = std::fs::File::options()
        .write(true)
        .open(ref_lock(m))
        .unwrap();
    file.set_modified(at).unwrap();
    drop(file);
    let at = std::fs::metadata(ref_lock(m)).unwrap().modified().unwrap();
    at.duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// A push this program stopped at its time limit left `refs/remotes/origin/main.lock`, and
/// every fetch after it failed for 90 minutes (2026-12-22).
#[test]
fn a_ref_lock_its_own_stopped_git_left_is_cleared_and_any_other_is_not() {
    let world = World::new();
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    assert!(mac.bash("s1", NEW).1);
    assert!(mac.sync().1);
    // Something to fetch, so the fetch has the ref to move.
    let at = left_lock(&pc, 600);
    let entry =
        |at: i64| json!([{"path": "refs/remotes/origin/main.lock", "at_ms": at, "len": 40}]);
    // Not known to be this program's: a running git may own it.
    let (out, ok) = pc.sync();
    assert!(!ok && out.contains("main.lock"), "{out}");
    assert!(ref_lock(&pc).exists());
    // Known, but written again since: another git's now.
    pc.set_sync("own-locks", entry(at - 5000));
    assert!(!pc.sync().1);
    assert!(ref_lock(&pc).exists());
    // The very file left behind.
    pc.set_sync("own-locks", entry(at));
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    assert!(!ref_lock(&pc).exists());
    assert!(pc.effort_text(1).contains("smooth the ink"));
    // Too fresh to be sure the stopped git is gone: kept for the next sync.
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose a over b: c\""
        )
        .1
    );
    assert!(mac.sync().1);
    let at = left_lock(&pc, 0);
    pc.set_sync("own-locks", entry(at));
    assert!(!pc.sync().1);
    assert!(ref_lock(&pc).exists());
}

/// The fetch itself, ended at its limit with the ref locked: what's left is noted as this
/// program's, and the next pull a minute on clears it.
#[test]
fn a_fetch_stopped_with_a_ref_locked_is_followed_by_one_that_goes_through() {
    let mut world = World::new();
    world.real_clock = true;
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    assert!(mac.bash("s1", NEW).1);
    assert!(mac.sync().1);
    // Git runs this with the ref's lock taken, and waits for it.
    let slow = pc.dir.0.join("slow");
    write(&slow, "");
    pc.notes_hook(
        "reference-transaction",
        &format!(
            "[ \"$1\" = prepared ] && grep -q refs/remotes/ && while [ -e '{}' ]; do sleep 0.2; done\nexit 0",
            slow.display().to_string().replace('\\', "/")
        ),
    );
    let (out, ok) = pc.sync();
    std::fs::remove_file(&slow).unwrap();
    assert!(!ok && out.contains("took over"), "{out}");
    assert!(ref_lock(&pc).exists(), "the stopped fetch left no lock");
    let record: Value =
        serde_json::from_slice(&std::fs::read(pc.state().join("sync.json")).unwrap()).unwrap();
    let noted = record["own-locks"].clone();
    assert!(
        noted.to_string().contains("refs/remotes/origin/main.lock"),
        "{record}"
    );
    // A minute on, and past the wait after a timeout.
    let age = std::time::SystemTime::now() - std::time::Duration::from_secs(90);
    let file = std::fs::File::options()
        .write(true)
        .open(ref_lock(&pc))
        .unwrap();
    file.set_modified(age).unwrap();
    drop(file);
    let at = std::fs::metadata(ref_lock(&pc))
        .unwrap()
        .modified()
        .unwrap();
    let at = at
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let mut noted = noted;
    for lock in noted.as_array_mut().unwrap() {
        lock["at_ms"] = at.into();
    }
    pc.set_sync("own-locks", noted);
    pc.set_sync("backoff_until_ms", 0.into());
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    assert!(!ref_lock(&pc).exists());
}

fn knowledge(m: &Machine, name: &str) -> Option<String> {
    std::fs::read_to_string(m.notes.join(format!("knowledge/{name}.md"))).ok()
}

/// Two machines level on `knowledge/<name>.md` files holding "one", then the mac's
/// `changed` ones, and a new one, pushed.
fn behind(world: &World, names: &[&str], changed: &[&str]) -> (Machine, Machine) {
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    let put = |name: &str, text: &str| write(&mac.notes.join(format!("knowledge/{name}.md")), text);
    for name in names {
        put(name, "one\n");
    }
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "notes"]);
    assert!(mac.sync().1);
    assert!(pc.sync().1);
    for name in changed.iter().chain(&["new"]) {
        put(name, "from the mac\n");
    }
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "more"]);
    assert!(mac.sync().1);
    (mac, pc)
}

/// Git stashed the hand edits and died before recording its rebase, which
/// `git rebase --abort` can't end: every write on the machine was refused until the owner
/// stepped in. A hook that refuses the rebase stops git at the same point.
#[test]
fn a_rebase_that_died_before_it_was_recorded_is_ended_and_the_edits_put_back() {
    let world = World::new();
    let (_mac, pc) = behind(&world, &["a", "gone", "moved"], &[]);
    write(&pc.notes.join("knowledge/a.md"), "by hand\n");
    git(&pc.notes, &["rm", "-q", "knowledge/gone.md"]);
    git(
        &pc.notes,
        &["mv", "knowledge/moved.md", "knowledge/here.md"],
    );
    pc.notes_hook("pre-rebase", "exit 1");
    let as_edited = || {
        assert_eq!(knowledge(&pc, "a").as_deref(), Some("by hand\n"));
        assert_eq!(knowledge(&pc, "gone"), None);
        assert_eq!(knowledge(&pc, "moved"), None);
        assert_eq!(knowledge(&pc, "here").as_deref(), Some("one\n"));
        assert!(git(&pc.notes, &["stash", "list"]).trim().is_empty());
    };
    let (out, ok) = pc.sync();
    assert!(!ok, "{out}");
    assert!(!pc.notes.join(".git/rebase-merge").exists());
    as_edited();
    let (out, ok) = pc.bash("p1", NEW);
    assert!(ok, "a write still lands: {out}");
    std::fs::remove_file(pc.notes.join(".git/hooks/pre-rebase")).unwrap();
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    as_edited();
    assert!(knowledge(&pc, "new").is_some());
}

/// The same, cut off again partway through its own clean-up: resumed by the next pull, with
/// anything written or committed since left as it is and the stash kept and named.
#[test]
fn a_clean_up_cut_short_is_finished_and_never_over_newer_text() {
    let world = World::new();
    let mac = world.machine("mac");
    for name in ["a", "b"] {
        write(&mac.notes.join(format!("knowledge/{name}.md")), "one\n");
    }
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "notes"]);
    assert!(mac.sync().1);
    let put = |name: &str, text: &str| write(&mac.notes.join(format!("knowledge/{name}.md")), text);
    let dir = mac.notes.join(".git/rebase-merge");
    // Stashed and undone, the clean-up's own record written, and git's folder half gone.
    let made = std::cell::Cell::new(0);
    let cut_short = || {
        put("a", "by hand\n");
        put("b", "by hand\n");
        // Two alike made in one second would be the same commit, and listed once.
        let nth = format!("autostash {}", made.replace(made.get() + 1));
        let id = git(&mac.notes, &["stash", "create", &nth]);
        git(
            &mac.notes,
            &["stash", "store", "-m", "autostash", id.trim()],
        );
        write(&dir.join("autostash"), &id);
        mac.set_sync("own-stash", json!({"id": id.trim(), "listed": true}));
        put("a", "one\n");
        put("b", "one\n");
    };
    let both = || (knowledge(&mac, "a").unwrap(), knowledge(&mac, "b").unwrap());
    let kept = || git(&mac.notes, &["stash", "list"]).lines().count();
    let pull = || {
        mac.set_sync("own-rebase", json!({"why": "x y", "at_ms": 1}));
        let (out, ok) = mac.sync();
        assert!(ok, "{out}");
        assert!(!dir.exists());
    };
    cut_short();
    pull();
    assert_eq!(both(), ("by hand\n".into(), "by hand\n".into()));
    assert_eq!(kept(), 0);
    assert!(plain_status(&mac).contains("nothing pending"));
    // One written on since.
    cut_short();
    put("b", "and on\n");
    pull();
    assert_eq!(both(), ("by hand\n".into(), "and on\n".into()));
    assert_eq!(kept(), 1);
    let said = plain_status(&mac);
    assert!(
        said.contains("knowledge/b.md") && !said.contains("knowledge/a.md"),
        "{said}"
    );
    // Committed on since: what looks undone is what that commit holds.
    cut_short();
    write(&mac.notes.join("knowledge/c.md"), "c\n");
    git(&mac.notes, &["add", "knowledge/c.md"]);
    git(&mac.notes, &["commit", "-qm", "by hand"]);
    pull();
    assert_eq!(both(), ("one\n".into(), "one\n".into()));
    assert_eq!(kept(), 2);
    assert!(plain_status(&mac).contains("knowledge/a.md"));
    // A file committed with CRLF, which git's own line-ending rule leaves alone.
    git(&mac.notes, &["stash", "clear"]);
    write(
        &mac.notes.join(".git/info/attributes"),
        "*.md text=auto eol=lf\n",
    );
    put("b", "one\r\n");
    let blob = git(
        &mac.notes,
        &["hash-object", "-w", "--no-filters", "knowledge/b.md"],
    );
    let entry = format!("100644,{},knowledge/b.md", blob.trim());
    git(&mac.notes, &["update-index", "--cacheinfo", &entry]);
    git(&mac.notes, &["commit", "-qm", "crlf"]);
    cut_short();
    put("b", "one\r\n");
    pull();
    assert_eq!(knowledge(&mac, "b").as_deref(), Some("by hand\n"));
    assert_eq!(kept(), 0);
    put("a", "one\n");
    put("b", "one\n");
    git(&mac.notes, &["commit", "-qam", "lf"]);
    // Another git holds the index: tried again by the next pull, not given up.
    git(&mac.notes, &["stash", "clear"]);
    cut_short();
    let index = mac.notes.join(".git/index.lock");
    write(&index, "");
    mac.set_sync("own-rebase", json!({"why": "x y", "at_ms": 1}));
    mac.sync();
    assert_eq!(kept(), 1);
    std::fs::remove_file(&index).unwrap();
    pull();
    assert_eq!(both(), ("by hand\n".into(), "by hand\n".into()));
    assert_eq!(kept(), 0);
    assert!(plain_status(&mac).contains("nothing pending"));
    // A full disk lost the record, and only the mark in git's folder is left.
    cut_short();
    git(&mac.notes, &["stash", "drop", "-q"]);
    mac.set_sync("own-stash", Value::Null);
    write(&dir.join("astrolabe-own"), "x y");
    let (out, ok) = mac.sync();
    assert!(ok && !dir.exists(), "{out}");
    assert_eq!(both(), ("by hand\n".into(), "by hand\n".into()));
    assert_eq!(kept(), 0);
    // The owner used the stash themselves and then thought better of one file.
    cut_short();
    git(&mac.notes, &["stash", "drop", "-q"]);
    put("b", "by hand\n");
    pull();
    assert_eq!(both(), ("one\n".into(), "by hand\n".into()));
    assert_eq!(kept(), 0);
}

/// A rebase folder with nothing recorded that this program didn't leave may be the owner's
/// rebase just starting.
#[test]
fn an_unrecorded_rebase_that_isnt_its_own_is_left_alone() {
    let world = World::new();
    let (_mac, pc) = behind(&world, &["a"], &[]);
    let dir = pc.notes.join(".git/rebase-merge");
    write(
        &dir.join("autostash"),
        "1111111111111111111111111111111111111111\n",
    );
    pc.set_sync("own-rebase", json!({"why": "x y", "at_ms": 1}));
    pc.set_sync(
        "own-stash",
        json!({"id": "2222222222222222222222222222222222222222", "listed": true}),
    );
    assert!(!pc.sync().1);
    assert!(dir.join("autostash").exists());
}

/// The owner's merge, stopped on a conflict: a pull in the meantime took the files it had
/// merged for its own leftovers, and the merge commit then undid the other machine's work.
#[test]
fn a_merge_the_owner_is_resolving_is_left_as_it_is() {
    let world = World::new();
    let (_mac, pc) = behind(&world, &["a", "b"], &["a", "b"]);
    write(&pc.notes.join("knowledge/a.md"), "ours\n");
    git(&pc.notes, &["commit", "-qam", "ours"]);
    git(&pc.notes, &["fetch", "-q"]);
    let merge = Command::new("git")
        .args(["-c", "user.email=t@example.com", "-c", "user.name=T"])
        .args(["merge", "-q", "origin/main"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(&pc.notes)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "it conflicts");
    let before = git(&pc.notes, &["status", "--porcelain"]);
    let (out, ok) = pc.sync();
    assert!(!ok && out.contains("a merge is under way"), "{out}");
    assert_eq!(git(&pc.notes, &["status", "--porcelain"]), before);
    assert_eq!(knowledge(&pc, "b").as_deref(), Some("from the mac\n"));
    assert_eq!(knowledge(&pc, "new").as_deref(), Some("from the mac\n"));
    // Resolved and staged, not yet committed: a rebase now would drop the merge.
    write(&pc.notes.join("knowledge/a.md"), "both\n");
    git(&pc.notes, &["add", "knowledge/a.md"]);
    let before = git(&pc.notes, &["status", "--porcelain"]);
    let (out, ok) = pc.sync();
    assert!(!ok && out.contains("a merge is under way"), "{out}");
    assert_eq!(git(&pc.notes, &["status", "--porcelain"]), before);
    assert!(pc.notes.join(".git/MERGE_HEAD").exists());
}

/// A program that opens a file after the pull has looked for one: git changes some files,
/// can't replace that one, and stops. Its half of the change is undone, or a save would
/// commit it, and the hand edits it had stashed go back.
#[cfg(windows)]
#[test]
fn a_checkout_that_died_partway_is_undone() {
    use std::os::windows::fs::OpenOptionsExt;
    let world = World::new();
    let (mac, pc) = behind(
        &world,
        &["a", "case", "edited", "folder", "held", "z"],
        &["a", "held", "z"],
    );
    git(&mac.notes, &["rm", "-q", "knowledge/edited.md"]);
    write(&mac.notes.join("knowledge/edited.md"), "one\ntwo\n");
    // Renamed only by case, which is one file on this disk.
    git(
        &mac.notes,
        &["mv", "knowledge/case.md", "knowledge/Case.md"],
    );
    // A folder where a file was.
    git(&mac.notes, &["rm", "-q", "knowledge/folder.md"]);
    write(&mac.notes.join("knowledge/folder.md/x.md"), "x\n");
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "again"]);
    assert!(mac.sync().1);
    write(&pc.notes.join("knowledge/edited.md"), "by hand\n");
    let (asked, ready) = (pc.dir.0.join("asked"), pc.dir.0.join("ready"));
    let sh = |p: &Path| p.display().to_string().replace('\\', "/");
    pc.notes_hook(
        "pre-rebase",
        &format!(
            ": > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\nexit 0",
            sh(&asked),
            sh(&ready)
        ),
    );
    std::thread::scope(|scope| {
        let holding = scope.spawn(|| {
            let started = std::time::Instant::now();
            while !asked.exists() {
                assert!(started.elapsed() < std::time::Duration::from_secs(60));
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let held = std::fs::File::options()
                .read(true)
                .share_mode(3)
                .open(pc.notes.join("knowledge/held.md"))
                .unwrap();
            write(&ready, "");
            held
        });
        let (out, ok) = pc.sync();
        assert!(!ok && out.contains("could not detach HEAD"), "{out}");
        let held = holding.join().unwrap();
        for name in ["a", "case", "folder", "held", "z"] {
            assert_eq!(knowledge(&pc, name).as_deref(), Some("one\n"), "{name}");
        }
        assert_eq!(knowledge(&pc, "new"), None);
        assert_eq!(knowledge(&pc, "edited").as_deref(), Some("by hand\n"));
        assert!(git(&pc.notes, &["stash", "list"]).trim().is_empty());
        assert_eq!(
            git(&pc.notes, &["status", "--porcelain"]).trim(),
            "M knowledge/edited.md"
        );
        drop(held);
    });
    // Free again, it goes through, and the edit that clashes with the mac's is named.
    let (out, _) = pc.sync();
    assert_eq!(
        knowledge(&pc, "a").as_deref(),
        Some("from the mac\n"),
        "{out}"
    );
    assert!(plain_status(&pc).contains("knowledge/edited.md"));
}

/// A job held a tracked file open on Windows, where git can't replace it: the pull died
/// partway, and saves were refused until the job ended (2026-12-24).
#[cfg(windows)]
#[test]
fn a_file_another_program_holds_open_puts_the_pull_off_and_nothing_else() {
    use std::os::windows::fs::OpenOptionsExt;
    let world = World::new();
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    assert!(mac.bash("s1", NEW).1);
    for name in ["held", "other"] {
        write(&mac.notes.join(format!("knowledge/{name}.md")), "one\n");
    }
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "notes"]);
    assert!(mac.sync().1);
    assert!(pc.sync().1);
    write(&mac.notes.join("knowledge/new.md"), "from the mac\n");
    git(&mac.notes, &["add", "knowledge"]);
    git(&mac.notes, &["commit", "-qm", "more"]);
    assert!(mac.sync().1);
    write(&pc.notes.join("knowledge/other.md"), "by hand\n");
    write(&pc.notes.join("knowledge/held.md"), "output\n");
    // Reading and writing shared, deleting not: how a shell's `>` opens its file.
    let held = std::fs::File::options()
        .append(true)
        .share_mode(3)
        .open(pc.notes.join("knowledge/held.md"))
        .unwrap();
    for _ in 0..2 {
        let (out, ok) = pc.sync();
        assert!(!ok && out.contains("knowledge/held.md"), "{out}");
        assert!(!pc.notes.join(".git/rebase-merge").exists());
        assert!(git(&pc.notes, &["stash", "list"]).trim().is_empty());
    }
    let other = || std::fs::read_to_string(pc.notes.join("knowledge/other.md")).unwrap();
    assert_eq!(other(), "by hand\n");
    let (out, ok) = pc.bash("p1", NEW);
    assert!(ok, "a write still lands: {out}");
    drop(held);
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    assert_eq!(other(), "by hand\n");
    assert!(pc.notes.join("knowledge/new.md").exists());
}
