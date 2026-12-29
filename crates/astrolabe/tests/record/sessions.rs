use super::*;

#[test]
fn a_finding_with_no_effort_is_one_journal_line_and_a_worker_saves_only_its_effort() {
    let world = World::new();
    let mac = world.machine("mac");
    // A question answered now: no effort, one sentence in the day file, tagged with the repo.
    let (out, ok) = mac.bash("s1", "astrolabe journal \"Found the Deck preset in the video settings: everything Low, render scale 0.75.\"");
    assert!(ok && out.contains("Journal line written"), "{out}");
    let journal = mac.journal_today();
    assert!(
        journal.starts_with("- Found the Deck preset in the video settings: everything Low, render scale 0.75. <!-- demo mac "),
        "{journal}"
    );
    assert_eq!(mac.log().lines().next(), Some("journal: demo"));
    // Findings don't replace each other: two in a day are two lines.
    assert!(mac.bash("s1", "astrolabe journal <<'ASTROLABE'\nWalk is 3.0 and sprint 4.8, in the player motor.\nASTROLABE\n").1);
    assert_eq!(mac.journal_today().lines().count(), 2);
    let (out, ok) = mac.bash("s1", "astrolabe journal --title x");
    assert!(!ok && out.contains("only --repo"), "{out}");
    let (out, ok) = mac.bash("s1", "astrolabe journal");
    assert!(!ok && out.contains("needs the sentence"), "{out}");
    // No hook: the plain command explains itself like an effort command does.
    let (plain, ok) = mac.run(&mac.demo, &["journal", "Something new"], "");
    assert!(!ok && plain.contains("NOT recorded"), "{plain}");
    // With an effort, the line belongs on the effort.
    assert!(mac.bash("s2", NEW).1);
    let (out, ok) = mac.bash("s2", "astrolabe journal \"x\"");
    assert!(!ok && out.contains("--journal"), "{out}");
    // A worker binds to its own effort for context and the guard, saves that effort's
    // record, and writes nothing else: the dispatcher files and journals.
    let (out, ok) = mac.bash(
        "w1",
        "astrolabe activate --effort 1 --worker --model opus --reasoning medium",
    );
    assert!(
        ok && out.contains("worker under that effort")
            && out.contains("No journal line")
            && !out.contains("--journal")
            && !out.contains("initiative new"),
        "{out}"
    );
    for cmd in [
        NEW,
        "astrolabe effort save --journal \"x\"",
        "astrolabe effort save --effort 2 --status done",
        "astrolabe journal \"x\"",
    ] {
        let (out, ok) = mac.bash("w1", cmd);
        assert!(
            !ok && out.contains("worker under effort 1") && out.contains("journal line"),
            "{cmd}: {out}"
        );
    }
    let (out, ok) = mac.bash(
        "w1",
        "astrolabe effort save --status active --decision \"ink over paint: cheaper\" <<'ASTROLABE'\nHalf done.\n\nNext: the rest.\nASTROLABE\n",
    );
    assert!(ok && out.contains("Saved effort 1"), "{out}");
    let text = mac.effort_text(1);
    assert!(
        text.contains("Half done.") && text.contains(": ink over paint: cheaper"),
        "{text}"
    );
    assert_eq!(
        mac.journal_today().lines().count(),
        2,
        "a worker journals nothing"
    );
    // A patch that quotes one is an edit: Codex's patch tool carries the patch as `command`,
    // and this context line, run by a shell, would be a real command substitution.
    let patch = "*** Begin Patch\n*** Update File: docs/commands.md\n@@\n `astrolabe effort save` updates the bound effort.\n+It says when the notes have no remote.\n*** End Patch\n";
    let input = json!({"session_id": "w1", "cwd": mac.demo, "tool_name": "apply_patch", "tool_use_id": "call-2", "tool_input": {"command": patch}});
    assert_eq!(mac.hook_json("pre-command", input), None);
    // Through a shell, the same words are still claimed and refused.
    let (out, ok) = mac.bash("w1", &format!("echo {}", patch.lines().nth(3).unwrap()));
    assert!(!ok && out.contains("refused"), "{out}");
    // Still a worker after a resume and after loading the effort again without the flag.
    assert!(
        mac.session_start("w1", "resume")
            .contains("worker under that effort")
    );
    let (out, ok) = mac.bash("w1", "astrolabe activate --effort 1");
    assert!(ok && out.contains("worker under that effort"), "{out}");
    let state: Value =
        serde_json::from_slice(&std::fs::read(mac.state().join("w1.json")).unwrap()).unwrap();
    assert_eq!(state["worker"], true);
    // Its edits nudge a save like any session's, since its effort's record is its own.
    mac.edit("w1", "Edit");
    assert!(mac.stop("w1", false, false).is_some());
}

#[test]
fn the_stop_nudge_fires_once_per_change_on_both_clients_and_never_loops() {
    let world = World::new();
    let mac = world.machine("mac");
    // Nothing bound, nothing edited: silence, however long the answer. A question answered
    // now is not an effort, and an ask here once turned a code review into a journal line.
    assert!(mac.stop("s1", false, false).is_none());
    let long = json!({"session_id": "s1", "cwd": mac.demo, "stop_hook_active": false, "last_assistant_message": "x".repeat(700)});
    assert!(mac.hook_json("stop", long).is_none());
    // An edit with no effort: one nudge to start one, then silence.
    mac.edit("s1", "Edit");
    let nudge = mac.stop("s1", false, false).unwrap();
    let text = nudge["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        text.contains("no effort recorded") && text.contains("not the owner"),
        "{text}"
    );
    assert!(mac.stop("s1", false, false).is_none(), "said once");
    // Bound: silence.
    assert!(mac.bash("s1", NEW).1);
    assert!(
        mac.stop("s1", false, false).is_none(),
        "baseline taken at create"
    );
    // Created, never saved, long answer: one ask, then silence until a save.
    let long = json!({"session_id": "s1", "cwd": mac.demo, "stop_hook_active": false, "last_assistant_message": "y".repeat(700)});
    let asked = mac.hook_json("stop", long.clone()).unwrap();
    assert!(
        asked["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("never saved"),
        "{asked}"
    );
    assert!(mac.hook_json("stop", long.clone()).is_none());
    assert!(mac.bash("s1", "astrolabe effort save --decision \"d0\"").1);
    assert!(mac.hook_json("stop", long).is_none(), "saved: no ask");
    // Another session's commit in the shared checkout, made while this one waited: silence.
    write(&mac.demo.join("a.txt"), "a");
    git(&mac.demo, &["add", "a.txt"]);
    git(&mac.demo, &["commit", "-q", "-m", "a"]);
    assert!(mac.stop("s1", false, true).is_none(), "not this session's");
    // So is one made before this session's turn, which only reads.
    write(&mac.demo.join("a.txt"), "theirs");
    assert!(mac.bash("s1", "cat a.txt").1);
    assert!(
        mac.stop("s1", false, true).is_none(),
        "a read changes nothing"
    );
    // Nor is one made between this session's turns, whatever its last turn read.
    write(&mac.demo.join("a.txt"), "theirs again");
    git(&mac.demo, &["commit", "-q", "-am", "theirs"]);
    assert!(mac.bash("s1", "cat a.txt").1);
    assert!(mac.stop("s1", false, true).is_none(), "between turns");
    // This session's own shell change: one nudge.
    assert!(mac.bash("s1", "printf b > b.txt").1);
    let nudge = mac.stop("s1", false, true).unwrap();
    assert_eq!(
        nudge["decision"], "block",
        "Codex continues only by a block"
    );
    let text = nudge["reason"].as_str().unwrap();
    assert!(
        text.contains("the repo changed since the last save of effort 1")
            && text.contains("not the owner"),
        "{text}"
    );
    assert!(mac.stop("s1", true, true).is_none(), "already continued");
    assert!(
        mac.stop("s1", false, true).is_none(),
        "acknowledged: no second nudge for the same change"
    );
    // A second edit to a dirty file changes the print; a save clears everything.
    assert!(mac.bash("s1", "printf bb > b.txt").1);
    assert!(mac.stop("s1", false, false).is_some());
    assert!(mac.bash("s1", "printf bbb > b.txt").1);
    assert!(
        mac.stop("s1", false, false).is_some(),
        "content, not file names"
    );
    // A change made before a save in the same turn is covered by it.
    assert!(mac.bash("s1", "printf c > b.txt").1);
    assert!(
        mac.bash(
            "s1",
            "astrolabe effort save <<'ASTROLABE'\nActive: g.\n\nNext: n.\nASTROLABE\n"
        )
        .1
    );
    assert!(mac.stop("s1", false, false).is_none(), "saved");
    // The guard's view of a commit, and an apply_patch, both mark.
    let (_, ok) = mac.bash("s1", "git commit --allow-empty -q -m nothing");
    assert!(ok);
    assert!(mac.stop("s1", false, false).is_some());
    assert!(mac.stop("s1", false, false).is_none());
    mac.edit("s1", "apply_patch");
    assert!(mac.stop("s1", false, false).is_some());
    // Session end closes the state; a fresh session on the same id still reloads it.
    assert!(
        mac.hook_json(
            "session-end",
            json!({"session_id": "s1", "cwd": mac.demo, "reason": "other"})
        )
        .is_none()
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(mac.state().join("s1.json")).unwrap()).unwrap();
    assert!(state["closed_ms"].is_number());
}

/// Catches: a session in plan mode holding back from `effort new`, because the start text no
/// longer said plan mode allows it (the slimmed start text of 2026-11-06 dropped it), and a
/// turn-end nudge that calls the plan file an edit.
#[test]
fn plan_mode_is_no_reason_to_skip_the_effort_and_a_plan_alone_is_nudged_as_a_plan() {
    let world = World::new();
    let mac = world.machine("mac");
    let start = mac.session_start("s1", "startup");
    assert!(
        start.contains("Plan mode doesn't block this command")
            && start.contains("create the effort before writing the plan"),
        "{start}"
    );
    let write = |session: &str, file: &str, mode: &str| {
        let input = json!({"session_id": session, "cwd": mac.demo, "permission_mode": mode, "tool_name": "Write", "tool_input": {"file_path": file}, "tool_response": {}});
        assert!(mac.hook_json("post-tool", input).is_none());
    };
    let said = |session: &str| {
        let nudge = mac.stop(session, false, false).unwrap();
        nudge["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // The plan file, in plan mode: the plan text, which says plan mode allows the fix.
    write("s1", "/home/o/.claude/plans/a-plan.md", "plan");
    let text = said("s1");
    assert!(
        text.contains("a plan was written") && text.contains("plan mode doesn't block it"),
        "{text}"
    );
    assert!(mac.stop("s1", false, false).is_none(), "said once");
    // A plan file is known by its folder too, whatever the mode says.
    write("s2", "C:/Users/o/.claude/plans/b.md", "default");
    assert!(said("s2").contains("a plan was written"));
    // In plan mode the plan file is the only file the app lets a session change.
    write("s3", "/elsewhere/plan.md", "plan");
    assert!(said("s3").contains("a plan was written"));
    // A plan and then real work: the edit text, as before.
    write("s4", "/home/o/.claude/plans/c.md", "plan");
    write("s4", "/repo/src/main.rs", "acceptEdits");
    let text = said("s4");
    assert!(text.contains("files were edited"), "{text}");
    // Real work first stays real work after a plan write.
    write("s5", "/repo/src/main.rs", "default");
    write("s5", "/home/o/.claude/plans/d.md", "plan");
    assert!(said("s5").contains("files were edited"));
    // An app that names no mode, editing a file outside any plans folder: as before.
    mac.edit("s6", "Edit");
    assert!(said("s6").contains("files were edited"));
}

#[test]
fn a_pickup_records_the_delivered_hash_for_stale_save_detection() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    // A pickup in another session records what was delivered, so its save is checked too.
    let (out, ok) = mac.bash("s2", "astrolabe activate --effort 1");
    assert!(ok, "{out}");
    let state: Value =
        serde_json::from_slice(&std::fs::read(mac.state().join("s2.json")).unwrap()).unwrap();
    assert!(state["delivered"].is_string(), "{state}");
    assert!(
        mac.bash("s1", "astrolabe effort save --decision \"from s1\"")
            .1
    );
    let (out, ok) = mac.bash("s2", "astrolabe effort save --decision \"from s2\"");
    assert!(
        !ok && out.contains("changed since it was delivered"),
        "{out}"
    );
}

#[test]
fn the_notes_checkout_names_the_repo_a_new_effort_is_for() {
    let world = World::new();
    let mac = world.machine("mac");
    let notes = mac.notes.clone();
    let (out, ok) = mac.bash_from("n1", &notes, NEW, None);
    assert!(!ok && out.contains("--repo <name>"), "{out}");
    assert!(!notes.join(shelf("0001-smooth-ink.md")).exists());
    let (out, ok) = mac.bash_from(
        "n1",
        &notes,
        "astrolabe effort new --title \"Seat\" --repo nope <<'ASTROLABE'\ngoal\nASTROLABE\n",
        None,
    );
    assert!(!ok && out.contains("repo add nope"), "{out}");
    let (out, ok) = mac.bash_from(
        "n1",
        &notes,
        "astrolabe effort new --title \"Seat\" --repo demo <<'ASTROLABE'\ngoal\nASTROLABE\n",
        None,
    );
    assert!(ok && out.contains("Effort 1 created"), "{out}");
    assert!(
        mac.effort_text(1).contains("repo: demo"),
        "{}",
        mac.effort_text(1)
    );
    // The seat's own saves commit under the session; that isn't work moving, so no nudge.
    let stop = || json!({"session_id": "n1", "cwd": notes, "stop_hook_active": false, "last_assistant_message": "done"});
    assert!(
        mac.hook_json("stop", stop()).is_none(),
        "a create is no work"
    );
    assert!(
        mac.bash_from(
            "n1",
            &notes,
            "astrolabe effort save <<'ASTROLABE'\nOne.\n\nTwo.\n\nThree.\nASTROLABE\n",
            None
        )
        .1
    );
    assert!(mac.hook_json("stop", stop()).is_none(), "a save is no work");
    // Another session's hand edit there is not this one's work.
    let day = notes
        .join("journal")
        .join(format!("{}.md", chrono::Local::now().format("%Y-%m-%d")));
    write(&day, "- Their line.\n");
    assert!(mac.hook_json("stop", stop()).is_none(), "another's edit");
    // A journal this session edits by hand nudges once; the save that then commits it doesn't.
    let line = "printf -- '- Their line.\\n- Hand line.\\n' > journal/";
    let (out, ok) = mac.bash_from(
        "n1",
        &notes,
        &format!("{line}{}", day.file_name().unwrap().to_str().unwrap()),
        None,
    );
    assert!(ok, "{out}");
    assert!(
        mac.hook_json("stop", stop()).is_some(),
        "a hand edit is work"
    );
    assert!(
        mac.bash_from(
            "n1",
            &notes,
            "astrolabe effort save <<'ASTROLABE'\nOne.\n\nTwo.\n\nThree more.\nASTROLABE\n",
            None
        )
        .1
    );
    assert!(
        git(&notes, &["status", "--porcelain"]).trim().is_empty(),
        "the save committed the hand edit"
    );
    assert!(
        mac.hook_json("stop", stop()).is_none(),
        "its own commit isn't work"
    );
    let (out, ok) = mac.bash_from(
        "n1",
        &notes,
        "printf 'OWNER-TEXT edited by hand' > knowledge/owner.md",
        None,
    );
    assert!(ok, "{out}");
    assert!(
        mac.hook_json("stop", stop()).is_some(),
        "a hand edit in the notes is"
    );
    assert!(mac.hook_json("stop", stop()).is_none(), "said once");
    // A finding with no effort names its repo the same way, from another session.
    let (out, ok) = mac.bash_from("n2", &notes, "astrolabe journal \"Found a thing.\"", None);
    assert!(!ok && out.contains("--repo <name>"), "{out}");
    let (out, ok) = mac.bash_from(
        "n2",
        &notes,
        "astrolabe journal --repo demo \"Found a thing.\"",
        None,
    );
    assert!(ok, "{out}");
    assert!(
        mac.journal_today().contains("Found a thing. <!-- demo "),
        "{}",
        mac.journal_today()
    );
    let (out, ok) = mac.bash_from("n2", &notes, "astrolabe journal --tick x \"No.\"", None);
    assert!(!ok && out.contains("only --repo"), "{out}");
    // Stamped by the work's repo, not the notes': the seat's branch and head say nothing.
    let text = mac.effort_text(1);
    assert!(
        text.contains("branch: \"\"") || text.contains("branch:\n") || text.contains("branch: ''"),
        "{text}"
    );
    assert!(
        !text.contains("head: ") || text.contains("head: \"\"") || text.contains("head: ''"),
        "{text}"
    );
    // In the repo's own folder, naming that repo is the same as leaving it out.
    let (out, ok) = mac.bash(
        "s1",
        "astrolabe effort new --title \"Two\" --repo demo <<'ASTROLABE'\ngoal\nASTROLABE\n",
    );
    assert!(ok && out.contains("Effort 2 created"), "{out}");
    assert!(out.contains("bound to this session"), "{out}");
    assert!(mac.effort_text(2).contains("status: active"));
}

/// A second product repo on this machine, `other`, registered by its folder.
fn other_repo(mac: &Machine) -> PathBuf {
    let other = mac.dir.0.join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let (out, ok) = mac.run(
        &mac.notes,
        &["repo", "add", "other", other.to_str().unwrap()],
        "",
    );
    assert!(ok, "{out}");
    other
}

#[test]
fn a_repos_folder_files_an_effort_for_another_repo_without_binding_it() {
    let world = World::new();
    let mac = world.machine("mac");
    let other = other_repo(&mac);
    // A name the notes don't know is refused, naming the ones they do; nothing is written.
    let (out, ok) = mac.bash_from(
        "o1",
        &other,
        "astrolabe effort new --title \"Elsewhere\" --repo nope <<'ASTROLABE'\ngoal\nASTROLABE\n",
        None,
    );
    assert!(!ok && out.contains("demo, other"), "{out}");
    assert!(!mac.notes.join(shelf("0001-elsewhere.md")).exists());
    // The shell sits in `other` and can't leave it, but the work is for demo.
    let (out, ok) = mac.bash_from(
        "o1",
        &other,
        "astrolabe effort new --title \"Elsewhere\" --repo demo <<'ASTROLABE'\ngoal\nASTROLABE\n",
        None,
    );
    assert!(ok && out.contains("Effort 1 created"), "{out}");
    assert!(out.contains("isn't bound"), "{out}");
    let text = mac.effort_text(1);
    assert!(text.contains("repo: demo"), "{text}");
    // Nobody is on it yet, and `other`'s branch and head say nothing about demo's work.
    assert!(text.contains("status: proposed"), "{text}");
    assert!(
        text.contains("branch: \"\"") || text.contains("branch: ''"),
        "{text}"
    );
    let state = mac.state().join("o1.json");
    let bound = std::fs::read(&state)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|s| s["effort"] == "1");
    assert!(!bound, "the session isn't bound to an effort it can't work");
    // A session in demo's folder loads it as any other.
    let (out, ok) = mac.bash("s1", "astrolabe activate --effort 1");
    assert!(ok, "{out}");
    // A finding with no effort names its repo the same way.
    let (out, ok) = mac.bash_from(
        "o2",
        &other,
        "astrolabe journal --repo demo \"Found a thing.\"",
        None,
    );
    assert!(ok, "{out}");
    assert!(
        mac.journal_today().contains("Found a thing. <!-- demo "),
        "{}",
        mac.journal_today()
    );
}

#[test]
fn a_filing_for_another_repo_is_refused_where_that_repo_couldnt_load_it_or_isnt_one() {
    let world = World::new();
    let mac = world.machine("mac");
    let other = other_repo(&mac);
    let new = |session: &str, cwd: &Path, repo: &str| {
        mac.bash_from(
            session,
            cwd,
            &format!("astrolabe effort new --title \"Elsewhere\" --repo {repo} <<'ASTROLABE'\ngoal\nASTROLABE\n"),
            None,
        )
    };
    let filed = || mac.notes.join(shelf("0001-elsewhere.md")).exists();
    // `other` is registered but has no repo note, which a session loading it there reads.
    let (out, ok) = new("d1", &mac.demo, "other");
    assert!(!ok && out.contains("knowledge/repos/other.md"), "{out}");
    assert!(!filed(), "nothing written");
    // So is a note there that a load couldn't read as text.
    std::fs::write(
        mac.notes.join("knowledge/repos/other.md"),
        [0xff, 0xfe, b'\n'],
    )
    .unwrap();
    git(&mac.notes, &["add", "-A"]);
    git(
        &mac.notes,
        &["commit", "-q", "-m", "a note that isn't text"],
    );
    let (out, ok) = new("d1", &mac.demo, "other");
    assert!(!ok && out.contains("knowledge/repos/other.md"), "{out}");
    assert!(!filed(), "nothing written");
    // The notes checkout's own name isn't a repo any work is for, from anywhere.
    for cwd in [&other, &mac.demo, &mac.notes] {
        let (out, ok) = new("a1", cwd, "agent");
        assert!(!ok && out.contains("notes checkout's own name"), "{out}");
    }
    assert!(!filed(), "nothing written");
    // A folder whose repo can't be told, as a note it might be can't be read, is refused,
    // not taken for another repo's.
    let third = mac.dir.0.join("third");
    std::fs::create_dir_all(&third).unwrap();
    git(&third, &["init", "-q", "-b", "main"]);
    git(&third, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(
        &third,
        &["remote", "add", "origin", "git@example.com:team/third.git"],
    );
    write(
        &mac.notes.join("knowledge/repos/third.md"),
        "---\nremote: not a remote\n---\nTHIRD\n",
    );
    git(&mac.notes, &["add", "-A"]);
    git(&mac.notes, &["commit", "-q", "-m", "a broken note"]);
    let (out, ok) = new("t1", &third, "demo");
    assert!(!ok && out.contains("knowledge/repos/third.md"), "{out}");
    assert!(!filed(), "nothing written");
}

#[test]
fn a_shell_edit_to_an_untracked_file_moves_the_print_with_spaces_and_from_a_subfolder() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    assert!(mac.stop("s1", false, false).is_none(), "baseline at create");
    // A file with a space in its name, edited twice by shell, no edit tool marking it.
    let (_, ok) = mac.bash("s1", "printf a > 'b c.txt'");
    assert!(ok);
    assert!(mac.stop("s1", false, false).is_some(), "new file");
    let (_, ok) = mac.bash("s1", "printf aa > 'b c.txt'");
    assert!(ok);
    assert!(
        mac.stop("s1", false, false).is_some(),
        "second edit, same name"
    );
    // From a subfolder: paths come from the repo root, not the session's folder.
    let sub = mac.demo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let stop_in = |dir: &Path| {
        mac.hook_json(
            "stop",
            json!({"session_id": "s1", "cwd": dir, "stop_hook_active": false, "last_assistant_message": "done"}),
        )
    };
    assert!(mac.bash_from("s1", &sub, "printf x > x.txt", None).1);
    assert!(stop_in(&sub).is_some(), "new file in a subfolder");
    assert!(mac.bash_from("s1", &sub, "printf xx > x.txt", None).1);
    assert!(stop_in(&sub).is_some(), "second edit from the subfolder");
    assert!(stop_in(&sub).is_none(), "said once per change");
}

#[test]
fn activation_reads_the_same_current_state_a_save_does() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let rel = astrolabe::notes::effort_files(&mac.notes)
        .into_iter()
        .find(|(n, _)| *n == 1)
        .unwrap()
        .1;
    let text = mac.effort_text(1);
    let (head, rest) = text.split_once("\n## Current state\n").unwrap();
    let edited = format!(
        "{head}\n\nHow a note looks:\n\n```md\n## Current state\nFENCED EXAMPLE\n```\n\n## Current state\n{rest}"
    );
    write(&mac.notes.join(&rel), &edited);
    git(&mac.notes, &["commit", "-qam", "hand edit"]);
    let (out, ok) = mac.bash("s2", "astrolabe activate --effort 1");
    assert!(ok, "{out}");
    let shown = out.split(", Current state\n").nth(1).unwrap_or_default();
    assert!(shown.contains("smooth the ink"), "{out}");
    assert!(!shown.contains("FENCED EXAMPLE"), "{out}");
    // A save from that delivery agrees, and keeps the example as text.
    let (out, ok) = mac.bash("s2", "astrolabe effort save --decision \"agreed\"");
    assert!(ok, "{out}");
    assert!(mac.effort_text(1).contains("smooth the ink"));
}

#[test]
fn many_untracked_files_still_move_the_print_without_reading_them_all() {
    let dir = TempDir::new();
    let repo = dir.0.join("proj");
    std::fs::create_dir_all(repo.join("node_modules")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    // More files than the print reads whole: the last ones count by size and time.
    for i in 0..400 {
        write(&repo.join(format!("node_modules/{i:03}.js")), "x");
    }
    let print = || {
        astrolabe::notes::RepoFacts::read(&repo)
            .unwrap()
            .fingerprint
    };
    let first = print();
    assert_eq!(first, print(), "the same tree, the same print");
    write(&repo.join("node_modules/399.js"), "xy");
    assert_ne!(first, print(), "an edit past the files read whole");
}

#[test]
fn the_print_reads_untracked_files_under_a_root_ending_in_a_space_and_odd_byte_names() {
    let dir = TempDir::new();
    // Windows drops a trailing space from a folder name, so only Unix can have such a root.
    let repo = dir.0.join(if cfg!(unix) { "proj " } else { "proj" });
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let print = || {
        astrolabe::notes::RepoFacts::read(&repo)
            .unwrap()
            .fingerprint
    };
    write(&repo.join("f.txt"), "a");
    let first = print();
    write(&repo.join("f.txt"), "b");
    assert_ne!(first, print(), "content read from the real root");
    // Names that aren't UTF-8, where the filesystem allows them (not APFS).
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = |b: &[u8]| repo.join(std::ffi::OsStr::from_bytes(b));
        if std::fs::write(name(b"n-\xff"), "x").is_ok() {
            let before = print();
            std::fs::rename(name(b"n-\xff"), name(b"n-\xfe")).unwrap();
            assert_ne!(before, print(), "two names, two prints");
            let before = print();
            std::fs::write(name(b"n-\xfe"), "xy").unwrap();
            assert_ne!(before, print(), "its content counts");
        }
    }
}

#[test]
fn a_command_that_only_names_an_effort_command_runs_as_itself() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let before = mac.effort_text(1);
    let journal = mac.journal_today();
    // Quoted text, a heredoc body and a comment aren't commands the shell runs, so the hook
    // leaves them to the shell and writes nothing.
    for (cmd, printed) in [
        (
            "echo \"next: astrolabe effort save --status done\"",
            "next: astrolabe effort save --status done",
        ),
        (
            "cat <<'EOF'\nastrolabe journal \"x\"\nEOF",
            "astrolabe journal \"x\"",
        ),
        ("echo ok # astrolabe effort save", "ok"),
    ] {
        let (out, ok) = mac.bash("s1", cmd);
        assert!(ok && out.trim() == printed, "{cmd:?}: {out}");
    }
    assert_eq!(mac.effort_text(1), before);
    assert_eq!(mac.journal_today(), journal);
    // Chained after another command, it's still claimed and refused, naming the chaining,
    // rather than run by whatever `astrolabe` is on PATH.
    let (out, ok) = mac.bash("s1", "true && astrolabe effort save --status done");
    assert!(
        !ok && out.starts_with("Effort command refused: it runs after `true` in the same call"),
        "{out}"
    );
}

/// Catches: a Codex agent asked again, on loading its new effort once more, to undo a rename
/// the owner made after the first.
#[test]
fn a_new_effort_asks_a_codex_agent_to_rename_its_thread_once() {
    let world = World::new();
    let mac = world.machine("mac");
    let (text, ok) = mac.bash_codex("c1", NEW);
    assert!(ok, "{text}");
    let number = text
        .strip_prefix("Effort ")
        .and_then(|t| t.split_whitespace().next())
        .unwrap()
        .to_owned();
    let wanted = format!("Rename this thread to \"{number} Smooth ink\"");
    assert!(text.contains(&wanted), "{text}");
    let (again, ok) = mac.bash_codex("c1", &format!("astrolabe activate --effort {number}"));
    assert!(ok && !again.contains("set_thread_title"), "{again}");
    // A Claude agent is told to use its own app's tool.
    let (text, ok) = mac.bash("s1", NEW);
    assert!(
        ok && text.contains("set_session_title") && !text.contains("set_thread_title"),
        "{text}"
    );
}

/// Catches: a session renamed for an effort it only filed for later, not one it took up.
#[test]
fn filing_an_effort_for_later_keeps_the_session_name_until_it_is_picked_up() {
    let world = World::new();
    let mac = world.machine("mac");
    let (text, ok) = mac.bash("s1", NEW);
    assert!(ok && text.contains("set_session_title"), "{text}");
    let named = |current: &str| {
        let input =
            json!({"session_id": "s1", "cwd": mac.demo, "prompt": "hi", "session_title": current});
        mac.hook_json("prompt", input)
    };
    let first = text
        .strip_prefix("Effort ")
        .and_then(|t| t.split_whitespace().next())
        .unwrap()
        .to_owned();
    let mine = format!("{first} Smooth ink");
    assert_eq!(named(&mine), None, "already called that by its agent");
    let later = "astrolabe effort new --title \"Later\" --status proposed <<'ASTROLABE'\nfor later\nASTROLABE\n";
    let (text, ok) = mac.bash("s1", later);
    assert!(ok && !text.contains("Rename this session"), "{text}");
    assert_eq!(named(&mine), None, "the name it had stays");
    let resumed =
        json!({"session_id": "s1", "cwd": mac.demo, "source": "resume", "session_title": mine});
    let resumed = mac.hook_json("session-start", resumed).unwrap();
    assert!(
        resumed["hookSpecificOutput"].get("sessionTitle").is_none(),
        "{resumed}"
    );
    // Picked up by name: now it takes the effort's name.
    let number = text
        .strip_prefix("Effort ")
        .and_then(|t| t.split_whitespace().next())
        .unwrap()
        .to_owned();
    let (text, ok) = mac.bash("s1", &format!("astrolabe activate --effort {number}"));
    let wanted = format!("Rename this session to \"{number} Later\"");
    assert!(ok && text.contains(&wanted), "{text}");
}

/// Every place the hook decides a command is astrolabe's asks the one question, so the
/// program by its `.exe` name or a full path is handled in the hook like the bare name,
/// not let through to run.
#[test]
fn the_hook_takes_astrolabe_by_its_exe_name_or_a_path() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let hook = |tool: &str, command: String| {
        let input = json!({"session_id": "s1", "cwd": mac.demo, "tool_name": tool, "tool_use_id": "call-9", "tool_input": {"command": command}});
        let answer = mac
            .hook_json("pre-command", input)
            .unwrap_or_else(|| panic!("the hook let it through to run: {command}"));
        answer["hookSpecificOutput"].clone()
    };
    // What the rewritten command reads.
    let shown = |answer: &Value| {
        let read = answer["updatedInput"]["command"].as_str().unwrap();
        let path = (read.strip_prefix("cat '"))
            .or_else(|| read.strip_prefix("Get-Content -Raw -Encoding UTF8 -LiteralPath '"))
            .and_then(|p| p.strip_suffix('\''))
            .unwrap_or_else(|| panic!("{answer}"));
        std::fs::read_to_string(path).unwrap()
    };
    for (tool, program) in [
        ("Bash", "astrolabe"),
        ("Bash", "astrolabe.exe"),
        ("Bash", "/Users/x/.local/bin/astrolabe"),
        ("Bash", "C:/Users/x/.local/bin/astrolabe.exe"),
        ("PowerShell", "C:\\Users\\x\\.local\\bin\\astrolabe.exe"),
        ("PowerShell", "& 'C:\\Users\\x\\.local\\bin\\astrolabe.exe'"),
    ] {
        // The machine switch is refused.
        let answer = hook(tool, format!("{program} off"));
        let why = answer["permissionDecisionReason"].as_str();
        assert!(
            why.is_some_and(|why| why.starts_with("The machine switch is the owner's")),
            "{program}: {answer}"
        );
        // The session's status is shown.
        let answer = hook(tool, format!("{program} activate --status"));
        let status = shown(&answer);
        assert!(
            status.starts_with("Astrolabe is on for effort 1"),
            "{program}: {status}"
        );
        // An approval is recorded, or refused in the hook, never run as a program.
        let allow =
            format!("{program} allow --once \"git push --force\" --said \"Yes, run that.\"");
        let answer = hook(tool, allow);
        let result = shown(&answer);
        if program.starts_with('&') {
            assert!(
                result.starts_with("Approval refused:"),
                "{program}: {result}"
            );
        } else {
            assert!(
                result.starts_with("Recorded the claimed owner approval."),
                "{program}: {result}"
            );
        }
    }
    // Another program with a like name is not astrolabe.
    for program in ["notastrolabe", "astrolabe.exe.bak", "/x/astrolabe2"] {
        let input = json!({"session_id": "s1", "cwd": mac.demo, "tool_name": "Bash", "tool_use_id": "call-9", "tool_input": {"command": format!("{program} activate --status")}});
        assert_eq!(mac.hook_json("pre-command", input), None, "{program}");
    }
}

/// The hook finds an astrolabe command the way it finds an effort command: wherever it
/// sits in the line, behind an assignment or `time`, with its words quoted or not. So the
/// machine switch, an approval and the session switch never reach the shell by a spelling
/// the effort commands are already caught in.
#[test]
fn the_hook_takes_an_astrolabe_command_wherever_it_sits_in_the_line() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let hook = |command: &str| {
        let input = json!({"session_id": "s1", "cwd": mac.demo, "tool_name": "Bash", "tool_use_id": "call-9", "tool_input": {"command": command}});
        mac.hook_json("pre-command", input)
            .map(|answer| answer["hookSpecificOutput"].clone())
    };
    let shown = |answer: &Value| {
        let read = answer["updatedInput"]["command"].as_str().unwrap();
        let path = (read.strip_prefix("cat '"))
            .and_then(|p| p.strip_suffix('\''))
            .unwrap_or_else(|| panic!("{answer}"));
        std::fs::read_to_string(path).unwrap()
    };
    for off in [
        "FOO=1 astrolabe off",
        "time astrolabe off",
        "cd x && astrolabe off",
        "astrolabe \"off\"",
        "astrolabe 'on'",
        "true; /Users/x/.local/bin/astrolabe.exe off",
    ] {
        let answer = hook(off).unwrap_or_else(|| panic!("the hook let it through: {off}"));
        let why = answer["permissionDecisionReason"].as_str();
        assert!(
            why.is_some_and(|why| why.starts_with("The machine switch is the owner's")),
            "{off}: {answer}"
        );
    }
    // A session switch is taken only when it's run alone, as before: with shell around it,
    // it runs bare and the program refuses it. Its words may be quoted.
    for switch in [
        "cd x && astrolabe activate --effort 1",
        "FOO=1 astrolabe activate --status",
        "astrolabe activate --status; ls",
    ] {
        assert_eq!(hook(switch), None, "{switch}");
    }
    let answer = hook("astrolabe \"activate\" \"--status\"").unwrap();
    assert!(shown(&answer).starts_with("Astrolabe is on for effort 1"));
    // An approval that isn't run alone is refused in the hook.
    let allow = "cd x && astrolabe allow --once \"git push --force\" --said \"Yes, run that.\"";
    let answer = hook(allow).unwrap_or_else(|| panic!("the hook let it through: {allow}"));
    let text = shown(&answer);
    assert!(text.starts_with("Approval refused:"), "{text}");
    // Text that only names a command is not one.
    for text in [
        "echo \"astrolabe off\"",
        "echo 'run astrolabe activate --off alone'",
        "grep -n \"astrolabe allow\" README.md # astrolabe off",
    ] {
        assert_eq!(hook(text), None, "{text}");
    }
}

/// Catches: the turn-end nudge firing on another session's commit in a shared checkout,
/// which was most of the nudges that led to no save (audit, 2026-11-18), while the session
/// that made the change, through either app's shell, is still nudged once.
#[test]
fn two_sessions_in_one_checkout_are_each_nudged_only_for_their_own_changes() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let (out, ok) = mac.bash("s2", "astrolabe activate --effort 1");
    assert!(ok, "{out}");
    // While s1 waits, s2's agent, on Codex, edits and commits by shell; then s1's turn reads.
    assert!(mac.bash_codex("s2", "printf two > two.txt").1);
    assert!(
        mac.bash_codex("s2", "git add two.txt && git commit -q -m two")
            .1
    );
    assert!(mac.bash("s1", "git status --short").1);
    assert!(
        mac.stop("s1", false, false).is_none(),
        "s2's commit isn't s1's"
    );
    let nudge = mac.stop("s2", false, true).unwrap();
    assert!(
        nudge["reason"]
            .as_str()
            .unwrap()
            .contains("since the last save of effort 1"),
        "{nudge}"
    );
    assert!(mac.stop("s2", false, true).is_none(), "said once");
    // The same in the notes checkout: s2's file there is not s1's to save.
    let notes = mac.notes.clone();
    assert!(
        mac.bash_from("s2", &notes, "printf r > .handoffs-report.md", None)
            .1
    );
    assert!(mac.bash_from("s1", &notes, "ls", None).1);
    let stop = |session: &str| {
        mac.hook_json(
            "stop",
            json!({"session_id": session, "cwd": notes, "stop_hook_active": false, "last_assistant_message": "done"}),
        )
    };
    assert!(stop("s1").is_none(), "s2's report isn't s1's");
    assert!(stop("s2").is_some(), "s2's own report is");
}

/// Catches: a command left running in the background writing after its turn ended, where no
/// turn's print sees it, so the session's own unsaved work was never nudged; and a print an
/// interrupted turn left behind, which made the next turn count other sessions' work again.
#[test]
fn a_backgrounded_command_is_nudged_and_an_interrupted_turn_leaves_no_print() {
    let world = World::new();
    let mac = world.machine("mac");
    assert!(mac.bash("s1", NEW).1);
    let other = |name: &str| {
        write(&mac.demo.join(name), name);
        git(&mac.demo, &["add", name]);
        git(&mac.demo, &["commit", "-q", "-m", name]);
    };
    // Started in the background; the turn ends before its write lands.
    let background = json!({"session_id": "s1", "cwd": mac.demo, "tool_name": "Bash", "tool_use_id": "call-1", "tool_input": {"command": "sleep 5 && printf late > late.txt", "run_in_background": true}});
    assert!(mac.hook_json("pre-command", background).is_none());
    assert!(
        mac.stop("s1", false, false).is_some(),
        "a backgrounded command"
    );
    assert!(mac.stop("s1", false, false).is_none(), "said once");
    // A turn interrupted after its first command never reaches its turn end. The session
    // closes; another session commits; the resumed session's next turn only reads.
    assert!(mac.bash("s1", "git status --short").1);
    let end = json!({"session_id": "s1", "cwd": mac.demo, "reason": "other"});
    assert!(mac.hook_json("session-end", end).is_none());
    other("one.txt");
    mac.session_start("s1", "resume");
    assert!(mac.bash("s1", "cat one.txt").1);
    assert!(
        mac.stop("s1", false, false).is_none(),
        "after a session end"
    );
    // The same with a rebind instead of a session end.
    assert!(mac.bash("s1", "git status --short").1);
    let (out, ok) = mac.bash("s1", "astrolabe activate --effort 1");
    assert!(ok, "{out}");
    other("two.txt");
    assert!(mac.bash("s1", "cat two.txt").1);
    assert!(mac.stop("s1", false, false).is_none(), "after a rebind");
}

/// Catches: an orchestrator on an initiative filing a member for another repo checked as a load
/// in this folder would be, which refuses it, instead of as a load in that repo's folder.
#[test]
fn a_member_filed_for_another_repo_from_the_bound_initiative_keeps_the_binding() {
    let world = World::new();
    let mac = world.machine("mac");
    other_repo(&mac);
    write(&mac.notes.join("knowledge/repos/other.md"), "OTHER-TEXT");
    git(&mac.notes, &["add", "-A"]);
    git(&mac.notes, &["commit", "-q", "-m", "other's note"]);
    assert!(mac.bash("s1", NEW).1);
    let initiative = "astrolabe initiative new --title \"Smooth ink\" <<'ASTROLABE'\nSmooth ink.\n\n## Efforts\nTether cap\nCap the tether.\nASTROLABE\n";
    assert!(mac.bash("s1", initiative).1);
    assert!(
        mac.bash("lead", "astrolabe activate --initiative smooth-ink")
            .1
    );
    let state = mac.state().join("lead.json");
    let before = std::fs::read_to_string(&state).unwrap();
    let (out, ok) = mac.bash(
        "lead",
        "astrolabe effort new --title \"Other ink\" --initiative smooth-ink --repo other <<'ASTROLABE'\nInk in the other repo.\nASTROLABE\n",
    );
    assert!(
        ok && out.contains("for repo other") && out.contains("isn't bound"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&state).unwrap(), before, "{out}");
    let text = mac.effort_text(3);
    for line in ["repo: other", "initiative: smooth-ink", "status: proposed"] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

/// A session started to read and answer only, from text its owner may not have written.
#[test]
fn a_read_only_session_writes_no_notes_and_keeps_the_guard() {
    let world = World::new();
    let mac = world.machine("mac");
    // One session already on an effort, and one that has nothing.
    assert!(mac.bash("bound", NEW).1);
    let read_only = [("AGENT_READ_ONLY", "1")];
    let files = |dir: &Path| {
        let mut all = Vec::new();
        let mut folders = vec![dir.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                match entry.file_type().unwrap().is_dir() {
                    true => folders.push(entry.path()),
                    false => all.push((entry.path(), std::fs::read(entry.path()).unwrap())),
                }
            }
        }
        all.sort();
        all
    };
    let git_state = || {
        let head = git(&mac.notes, &["rev-parse", "HEAD"]);
        (head, git(&mac.notes, &["status", "--porcelain"]))
    };
    // The filing above asked for a sync, and a second ask would look the same.
    mac.sync_requested();
    let before = (git_state(), files(&mac.state()));
    let hook = |event: &str, input: &Value, env: &[(&str, &str)]| {
        let args = ["hook", event, "--if-active"];
        let (out, ok) = mac.run_env(&mac.demo, &args, &input.to_string(), env);
        assert!(ok, "{out}");
        out.trim().to_owned()
    };
    let commands = [
        NEW,
        "astrolabe journal \"Found it.\"",
        "astrolabe effort save --status active <<'ASTROLABE'\nx\n\ny\n\nz\nASTROLABE\n",
        "astrolabe lesson close lessons/2026-01-01-x.md --as \"nothing\"",
        "astrolabe notes sync",
        "astrolabe activate --effort 1",
        "astrolabe activate --off",
    ];
    for session in ["free", "bound"] {
        for extra in [
            json!({"tool_name": "Bash"}),
            json!({"tool_name": "PowerShell"}),
            json!({"tool_name": "shell_command", "turn_id": "t1"}),
            json!({"tool_name": "Bash", "agent_id": "a1"}),
        ] {
            let ask = |command: &str| {
                let mut input = json!({"session_id": session, "cwd": mac.demo, "tool_use_id": "c", "tool_input": {"command": command}});
                for (key, value) in extra.as_object().unwrap() {
                    input[key] = value.clone();
                }
                hook("pre-command", &input, &read_only)
            };
            for command in commands {
                assert_eq!(ask(command), "", "{session} {extra}: {command}");
            }
        }
        let input = json!({"session_id": session, "cwd": mac.demo, "source": "startup", "tool_name": "Write", "tool_input": {"file_path": mac.demo.join("a")}, "last_assistant_message": "done"});
        let start = hook("session-start", &input, &read_only);
        assert!(
            start.contains("read and answer only")
                && start.contains("knowledge/repos/demo.md")
                && !start.contains("effort new"),
            "{start}"
        );
        for quiet in ["prompt", "post-tool", "stop", "session-end"] {
            assert_eq!(hook(quiet, &input, &read_only), "", "{quiet}");
        }
    }
    let start = json!({"session_id": "free", "cwd": mac.demo, "source": "startup"});
    // The program refuses too, for a command no hook saw.
    for args in [
        &["notes", "sync"][..],
        &["off"],
        &["home"],
        &["journal", "x"],
        &["repo", "add", "x"],
    ] {
        let (out, ok) = mac.run_env(&mac.demo, args, "", &read_only);
        assert!(
            !ok && out.contains("read and answer only"),
            "{args:?}: {out}"
        );
    }
    assert!(mac.run_env(&mac.demo, &["--version"], "", &read_only).1);
    assert_eq!((git_state(), files(&mac.state())), before);
    // The guard judges it as it does any session.
    let input = json!({"session_id": "free", "cwd": mac.demo, "tool_name": "Bash", "tool_input": {"command": "pkill x"}});
    let denied = hook("pre-command", &input, &read_only);
    assert!(denied.contains("\"deny\""), "{denied}");
    assert_eq!(denied, hook("pre-command", &input, &[]));
    // Off, an ordinary session is as it was.
    let off = [("AGENT_READ_ONLY", "0")];
    assert!(hook("session-start", &start, &off).contains("effort new"));
    assert!(mac.bash_env("s1", NEW, &[("AGENT_READ_ONLY", "")]).1);
    assert_ne!(git_state(), before.0);
}
