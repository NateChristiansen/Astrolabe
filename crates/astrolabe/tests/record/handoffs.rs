//! Hand-off files under `.handoffs/` travel with the save that owns them, so a brief written
//! on one machine reaches the other with no hand git, and nothing of another's rides along.
use super::*;

/// Paths the last commit touched.
fn committed(m: &Machine) -> Vec<String> {
    let out = git(&m.notes, &["show", "--name-only", "--format=", "HEAD"]);
    // The first write anywhere adds the line-ending rules; that's not this change.
    (out.lines())
        .filter(|l| *l != ".gitattributes")
        .map(str::to_owned)
        .collect()
}

/// `git status --porcelain` lines, untracked files one by one.
fn status(m: &Machine) -> String {
    git(
        &m.notes,
        &["status", "--porcelain", "--untracked-files=all"],
    )
}

const PAGE: &str = "---\nstatus: active\nrepo: demo\n---\n# Quill\n\nQuill work.\n";

/// Effort 1 is bound to `s1` and a member of the initiative `quill`.
fn member(m: &Machine) {
    write(&m.notes.join("initiatives/quill.md"), PAGE);
    git(&m.notes, &["add", "initiatives"]);
    git(&m.notes, &["commit", "-qm", "page"]);
    let (out, ok) = m.bash("s1", NEW);
    assert!(ok, "{out}");
    let (out, ok) = m.bash("s1", "astrolabe effort save --initiative \"Quill\"");
    assert!(ok, "{out}");
}

/// Catches: a save that swept another worker's file, another folder's or a staged leftover
/// into its commit, or carried binary or oversized evidence, or left them unnamed.
#[test]
fn a_members_save_carries_only_its_own_numbered_text_files() {
    let world = World::new();
    let mac = world.machine("mac");
    member(&mac);
    let h = mac.notes.join(".handoffs");
    write(&h.join("quill/1-report.md"), "# Report\n");
    write(&h.join("quill/1-procedure/run.sh"), "echo run\n");
    write(
        &h.join("quill/2-report.md"),
        "half written by another worker\n",
    );
    write(&h.join("quill/worker-rules.md"), "the orchestrator's\n");
    write(&h.join("other/1-report.md"), "another folder\n");
    write(&h.join("1-loose.md"), "loose at the top\n");
    std::fs::write(h.join("quill/1-trace.bin"), b"PK\0\x03binary").unwrap();
    write(&h.join("quill/1-big.log"), &"x".repeat(256 * 1024 + 1));
    write(&h.join("quill/2-staged.md"), "staged by another\n");
    write(&mac.notes.join("knowledge/staged.md"), "staged by hand\n");
    git(
        &mac.notes,
        &["add", ".handoffs/quill/2-staged.md", "knowledge/staged.md"],
    );
    let (out, ok) = mac.bash(
        "s1",
        "astrolabe effort save --decision \"chose ink over paint: it dries\"",
    );
    assert!(ok, "{out}");
    let mut files = committed(&mac);
    files.sort();
    assert_eq!(
        files,
        [
            ".handoffs/quill/1-procedure/run.sh",
            ".handoffs/quill/1-report.md",
            shelf("0001-smooth-ink.md").as_str(),
        ],
        "{out}"
    );
    assert!(
        out.contains(".handoffs/quill/1-trace.bin (binary)")
            && out.contains(".handoffs/quill/1-big.log (over 256 KiB)")
            && out.contains("stay on this machine"),
        "{out}"
    );
    for other in ["2-report.md", "worker-rules.md", "other/1-report.md"] {
        assert!(!out.contains(other), "only what it left of its own: {out}");
    }
    let status = status(&mac);
    for line in [
        "A  .handoffs/quill/2-staged.md",
        "A  knowledge/staged.md",
        "?? .handoffs/quill/2-report.md",
        "?? .handoffs/quill/worker-rules.md",
        "?? .handoffs/other/1-report.md",
        "?? .handoffs/1-loose.md",
        "?? .handoffs/quill/1-trace.bin",
        "?? .handoffs/quill/1-big.log",
    ] {
        assert!(status.contains(line), "{line}\n{status}");
    }
    // The next save names them again, since they still haven't left this machine.
    let (out, ok) = mac.bash(
        "s1",
        "astrolabe effort save --decision \"chose dry over wet: faster\"",
    );
    assert!(ok && out.contains("1-trace.bin (binary)"), "{out}");
    assert_eq!(committed(&mac), [shelf("0001-smooth-ink.md")]);
}

/// Catches: a brief that sat on one machine because only hand git would have carried it.
#[test]
fn a_brief_written_on_one_machine_reads_on_the_other_after_the_next_save() {
    let world = World::new();
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    member(&mac);
    write(
        &mac.notes.join(".handoffs/quill/1-brief.md"),
        "# Brief\n\nDo the ink.\n",
    );
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose a brief over chat: it lasts\""
        )
        .1
    );
    assert!(mac.sync().1);
    assert!(pc.sync().1);
    assert_eq!(
        std::fs::read_to_string(pc.notes.join(".handoffs/quill/1-brief.md")).unwrap(),
        "# Brief\n\nDo the ink.\n"
    );
    // An edit and a removal travel the same way.
    write(
        &mac.notes.join(".handoffs/quill/1-brief.md"),
        "# Brief\n\nDone.\n",
    );
    write(&mac.notes.join(".handoffs/quill/1-old.md"), "old\n");
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose done over more: enough\""
        )
        .1
    );
    std::fs::remove_file(mac.notes.join(".handoffs/quill/1-old.md")).unwrap();
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose less over more: tidy\""
        )
        .1
    );
    assert!(committed(&mac).contains(&".handoffs/quill/1-old.md".to_owned()));
    assert!(mac.sync().1);
    assert!(pc.sync().1);
    assert!(
        std::fs::read_to_string(pc.notes.join(".handoffs/quill/1-brief.md"))
            .unwrap()
            .contains("Done.")
    );
    assert!(!pc.notes.join(".handoffs/quill/1-old.md").exists());
}

/// Catches: an orchestrator's page save leaving its folder's briefs behind, or reaching into
/// another initiative's folder or the loose files at the top.
#[test]
fn an_initiatives_save_carries_its_whole_folder() {
    let world = World::new();
    let mac = world.machine("mac");
    write(&mac.notes.join("initiatives/quill.md"), PAGE);
    git(&mac.notes, &["add", "initiatives"]);
    git(&mac.notes, &["commit", "-qm", "page"]);
    let (out, ok) = mac.bash("lead", "astrolabe activate --initiative quill");
    assert!(ok, "{out}");
    let h = mac.notes.join(".handoffs");
    write(&h.join("quill/worker-rules.md"), "rules\n");
    write(&h.join("quill/2-brief.md"), "brief\n");
    write(&h.join("quill-two/1-brief.md"), "another initiative\n");
    write(&h.join("loose.md"), "loose\n");
    let (out, ok) = mac.bash(
        "lead",
        "astrolabe effort save --decision \"chose two workers over one: parallel\"",
    );
    assert!(ok, "{out}");
    let mut files = committed(&mac);
    files.sort();
    assert_eq!(
        files,
        [
            ".handoffs/quill/2-brief.md",
            ".handoffs/quill/worker-rules.md",
            "initiatives/quill.md",
        ]
    );
    let status = status(&mac);
    assert!(
        status.contains("?? .handoffs/quill-two/1-brief.md")
            && status.contains("?? .handoffs/loose.md"),
        "{status}"
    );
}

/// Catches: an effort with no initiative carrying nothing, or a loose file or another
/// effort's folder at the top of `.handoffs/`.
#[test]
fn an_effort_with_no_initiative_carries_the_folders_named_for_its_number() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let h = mac.notes.join(".handoffs");
    write(&h.join("1/brief.md"), "brief\n");
    write(&h.join("0001-eval/results.md"), "results\n");
    write(&h.join("0001-cleanup-brief.md"), "loose\n");
    write(&h.join("12-eval/results.md"), "effort 12's\n");
    write(&h.join("eval-harness/1-notes.md"), "a freeform folder\n");
    let (out, ok) = mac.bash(
        "s1",
        "astrolabe effort save --decision \"chose eval over guess: evidence\"",
    );
    assert!(ok, "{out}");
    let mut files = committed(&mac);
    files.sort();
    assert_eq!(
        files,
        [
            ".handoffs/0001-eval/results.md",
            ".handoffs/1/brief.md",
            shelf("0001-smooth-ink.md").as_str(),
        ]
    );
}

/// Catches: the other machine's pull stopping for good on an untracked copy of a hand-off
/// file this save committed, which `rebase --autostash` doesn't keep, including a copy that
/// differs only in line endings; and a copy with other text being discarded.
#[test]
fn an_identical_untracked_copy_on_the_other_machine_gives_way_and_a_different_one_is_set_aside() {
    let world = World::new();
    let mac = world.machine("mac");
    let pc = world.machine("pc");
    member(&mac);
    assert!(mac.sync().1);
    assert!(pc.sync().1);
    // The same brief copied across by hand, and one that differs.
    write(
        &mac.notes.join(".handoffs/quill/1-brief.md"),
        "# Brief\n\nDo it.\n",
    );
    write(&mac.notes.join(".handoffs/quill/1-report.md"), "# Report\n");
    // Windows' PowerShell writes CRLF: the same text as the LF the Mac committed.
    write(
        &pc.notes.join(".handoffs/quill/1-brief.md"),
        "# Brief\r\n\r\nDo it.\r\n",
    );
    write(
        &pc.notes.join(".handoffs/quill/1-report.md"),
        "# Report, the PC's\n",
    );
    write(
        &pc.notes.join(".handoffs/quill/2-draft.md"),
        "another worker's\n",
    );
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose a brief over chat: it lasts\""
        )
        .1
    );
    assert!(mac.sync().1);
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    let aside = ".handoffs/quill/1-report.pc-copy.md";
    let (status, _) = pc.run(&pc.notes, &["notes", "status"], "");
    assert!(
        status.contains(aside) && !status.contains("1-brief"),
        "{status}"
    );
    assert_eq!(
        std::fs::read_to_string(pc.notes.join(aside)).unwrap(),
        "# Report, the PC's\n",
        "a copy that differs is never discarded"
    );
    // The same clash again never writes over the copy already set aside.
    write(&mac.notes.join(".handoffs/quill/1-more.md"), "mac\n");
    write(&pc.notes.join(".handoffs/quill/1-more.md"), "pc\n");
    write(
        &pc.notes.join(".handoffs/quill/1-more.pc-copy.md"),
        "earlier\n",
    );
    // Elsewhere a second copy would read as another record, so that stays the owner's call.
    write(&mac.notes.join("lessons/clash.md"), "mac\n");
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save --decision \"chose two files over one: both last\""
        )
        .1
    );
    assert!(mac.sync().1);
    write(&pc.notes.join("lessons/clash.md"), "pc\n");
    let (out, ok) = pc.sync();
    assert!(
        !ok && out.contains("nothing was pulled") && out.contains("lessons/clash.md"),
        "{out}"
    );
    assert!(
        !pc.notes
            .join(".handoffs/quill/1-more.pc-copy-2.md")
            .exists()
    );
    std::fs::remove_file(pc.notes.join("lessons/clash.md")).unwrap();
    let (out, ok) = pc.sync();
    assert!(ok, "{out}");
    let quill =
        |name: &str| std::fs::read_to_string(pc.notes.join(".handoffs/quill").join(name)).unwrap();
    assert_eq!(quill("1-more.md"), "mac\n");
    assert_eq!(quill("1-more.pc-copy.md"), "earlier\n");
    assert_eq!(quill("1-more.pc-copy-2.md"), "pc\n");
    let tracked = git(&pc.notes, &["ls-files", ".handoffs"]);
    assert!(
        tracked.contains("1-brief.md") && tracked.contains("1-report.md"),
        "{tracked}"
    );
    assert_eq!(
        std::fs::read_to_string(pc.notes.join(".handoffs/quill/1-report.md")).unwrap(),
        "# Report\n"
    );
    assert!(pc.notes.join(".handoffs/quill/2-draft.md").exists());
}

/// 700 hand-off files for effort 1's evidence folder, the paths of which pass Windows'
/// 32,767-character command line.
fn evidence(m: &Machine) -> PathBuf {
    let dir = m
        .notes
        .join(".handoffs/quill/1-evidence-from-a-long-running-measurement");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..700 {
        std::fs::write(
            dir.join(format!("sample-number-{i:04}.txt")),
            format!("{i}\n"),
        )
        .unwrap();
    }
    dir
}

/// How many of the evidence files git tracks.
fn tracked(m: &Machine) -> usize {
    git(&m.notes, &["ls-files", "--", ".handoffs/quill"])
        .lines()
        .filter(|l| l.contains("sample-number"))
        .count()
}

/// Catches: a first save over a big hand-off folder passing Windows' 32,767-character
/// command line, which would fail that save on every replay. The hook stops before its first
/// add, so the save is finished by the sync, where no clock splits it: its own commit names
/// all 700 paths on every machine, however slow.
#[test]
fn a_save_over_more_paths_than_a_windows_command_line_holds_commits_them_all() {
    let world = World::new();
    let mac = world.machine("mac");
    member(&mac);
    evidence(&mac);
    let env = [("ASTROLABE_HOOK_TEST_STALL", "add:60000")];
    let (out, ok) = mac.bash_env(
        "s1",
        "astrolabe effort save --decision \"chose all over some: complete\"",
        &env,
    );
    assert!(!ok && out.contains("ran out of time"), "{out}");
    assert_eq!(tracked(&mac), 0);
    let (out, ok) = mac.sync();
    assert!(ok, "{out}");
    assert_eq!(committed(&mac).len(), 701, "{out}");
    assert!(mac.effort_text(1).contains("chose all over some: complete"));
    assert!(!status(&mac).contains("sample-number"));
}

/// Catches: a hook adding hand-off files past its time, which on a Windows PC ran a first
/// save over hundreds of them into the out-of-time denial; and files it had no time for
/// left on this machine for good, or the save failing over them.
#[test]
fn a_hook_short_of_time_commits_the_save_and_leaves_the_rest_to_the_sync() {
    let world = World::new();
    let mac = world.machine("mac");
    member(&mac);
    evidence(&mac);
    // After the first batch, the hook's clock is past where another may start.
    let env = [("ASTROLABE_HOOK_TEST_STALL", "handoffs:=11000")];
    let (out, ok) = mac.bash_env(
        "s1",
        "astrolabe effort save --decision \"chose all over some: complete\"",
        &env,
    );
    assert!(
        ok && out.starts_with("Saved effort 1")
            && out.contains("600 hand-off files wait for the next notes sync to commit them"),
        "{out}"
    );
    assert!(mac.effort_text(1).contains("chose all over some: complete"));
    assert_eq!(committed(&mac).len(), 101, "{out}");
    assert_eq!(tracked(&mac), 100);
    let (out, ok) = mac.sync();
    assert!(ok, "{out}");
    assert_eq!(tracked(&mac), 700);
    assert!(!status(&mac).contains("sample-number"));
    assert!(!mac.state().join("handoffs-left.json").exists());
    // Nothing is left for the next sync.
    let log = mac.log();
    assert!(mac.sync().1);
    assert_eq!(mac.log(), log);
}

/// Catches: a hand-off file git won't take holding back every push from this machine, with
/// the reason only in a log; and the files staying staged, or never tried again.
#[test]
fn leftover_hand_off_files_that_wont_commit_hold_back_no_push_and_are_said() {
    let world = World::new();
    let mac = world.machine("mac");
    member(&mac);
    evidence(&mac);
    let env = [("ASTROLABE_HOOK_TEST_STALL", "handoffs:=11000")];
    let (out, ok) = mac.bash_env(
        "s1",
        "astrolabe effort save --decision \"chose all over some: complete\"",
        &env,
    );
    assert!(ok && out.contains("600 hand-off files wait"), "{out}");
    // A commit hook in the notes that refuses every commit: the sync's own leftover commit
    // fails, and nothing else of the sync makes one.
    let hook = mac.notes.join(".git/hooks/pre-commit");
    write(&hook, "#!/bin/sh\nexit 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (out, ok) = mac.sync();
    assert!(ok && out.contains("pushed"), "{out}");
    assert_eq!(
        git(&mac.notes, &["rev-list", "--count", "@{upstream}..HEAD"]).trim(),
        "0"
    );
    assert_eq!(tracked(&mac), 100);
    assert!(!git(&mac.notes, &["diff", "--cached", "--name-only"]).contains("sample-number"));
    let (said, _) = mac.run(&mac.notes, &["notes", "status"], "");
    assert!(
        said.contains("Hand-off files a save left for the sync weren't committed"),
        "{said}"
    );
    // Once git takes them, the next sync commits them and the warning goes.
    std::fs::remove_file(&hook).unwrap();
    assert!(mac.sync().1);
    assert_eq!(tracked(&mac), 700);
    let (said, _) = mac.run(&mac.notes, &["notes", "status"], "");
    assert!(!said.contains("Hand-off files"), "{said}");
}

/// Catches: a queued save's reply saying it was saved and nothing of the hand-off files its
/// commit left for the sync.
#[test]
fn a_queued_saves_reply_counts_the_hand_off_files_it_left() {
    let world = World::new();
    let mac = world.machine("mac");
    member(&mac);
    evidence(&mac);
    let notes = astrolabe::notes::Notes::new(mac.notes.clone(), mac.state());
    let held = notes.lock().unwrap();
    let env = [("ASTROLABE_HOOK_TEST_STALL", "handoffs:=11000")];
    let (out, ok) = std::thread::scope(|scope| {
        let save = scope.spawn(|| {
            mac.bash_env(
                "s1",
                "astrolabe effort save --decision \"chose all over some: complete\"",
                &env,
            )
        });
        // Let go once the save has queued, so its own hook commits it.
        let queued = || {
            (std::fs::read_dir(mac.state().join("ops")).into_iter())
                .flatten()
                .flatten()
                .filter_map(|e| std::fs::read(e.path()).ok())
                .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
                .any(|op| op["queued"] == true)
        };
        let started = std::time::Instant::now();
        while !queued() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(30),
                "never queued"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(held);
        save.join().unwrap()
    });
    assert!(
        ok && out.starts_with("Saved effort 1")
            && out.contains("600 hand-off files wait for the next notes sync to commit them"),
        "{out}"
    );
    assert_eq!(tracked(&mac), 100);
}
