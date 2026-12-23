use super::*;

/// Include the board, Git index and state in the comparison. A plain git status can
/// refresh the index even when there are no changes to report.
fn files(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut result = vec![];
    result.push((
        dir.to_owned(),
        dir.metadata().unwrap().modified().unwrap(),
        vec![],
    ));
    for item in std::fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            result.extend(files(&path));
        } else {
            let modified = path.metadata().unwrap().modified().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            result.push((path, modified, bytes));
        }
    }
    result.sort();
    result
}

#[test]
fn requests_and_review_gaps_come_from_the_board_without_writing() {
    let world = World::new();
    let m = world.machine("desk");
    let stamp = "2026-04-02T10:00:00+02:00";
    for (title, status, wait, updated) in [
        ("0001 Ink", "review", "owner: choose a pen", stamp),
        (
            "Paper",
            "active",
            "owner: pick a size",
            "2026-04-02T04:30-04:00",
        ),
        (
            "0002 Color",
            "blocked",
            "owner: pick a tint",
            "2026-04-02T09:20:00+00:00",
        ),
        ("0003 Fold", "review", "", stamp),
        ("0004 Ruler", "review", "team: review", stamp),
        ("0005 Closed", "done", "owner: old request", stamp),
        ("0006 Edge", "review", "team: land", stamp),
        ("0007 Stack", "blocked", "dispatcher: check", stamp),
        ("0008 Pad", "active", "owner: buy paper", ""),
    ] {
        let file = match title.split_once(' ') {
            Some((n, name)) => format!("efforts/{n}-{}.md", name.to_lowercase()),
            None => "initiatives/paper.md".to_owned(),
        };
        write(
            &m.notes.join(file),
            &format!(
                "---\nstatus: {status}\nrepo: demo\nwaits_for: \"{wait}\"\nupdated: \"{updated}\"\nsaved_by: north · agent\n---\n# {title}\n\n## Current state\nA draft.\n"
            ),
        );
    }
    write(&m.notes.join("home.html"), "keep this page");
    let before = files(&m.dir.0);
    let (out, ok) = m.run(&m.demo, &["inbox"], "");
    assert!(ok && out.starts_with("Needs you (4)"), "{out}");
    assert_eq!(files(&m.dir.0), before);
    let (needs, checks) = out.split_once("Reviews to check (1)").unwrap();
    let titles = needs
        .lines()
        .filter_map(|l| l.strip_prefix("- ")?.split_once(" · ").map(|p| p.0))
        .collect::<Vec<_>>();
    assert_eq!(titles, ["Color", "Paper", "Ink", "Pad"]);
    assert!(
        needs.contains("Paper · pick a size\n  Last saved 2026-04-02T04:30-04:00 by north · agent")
    );
    assert!(needs.contains("/initiatives/paper.md)") && needs.contains("/efforts/0001-ink.md)"));
    assert!(checks.contains("Fold") && checks.contains("No reviewer"));
    assert!(!m.run(&m.demo, &["inbox", "--all"], "").1);
}

#[test]
fn a_failed_pull_with_nothing_to_push_still_leads_an_empty_inbox() {
    let world = World::new();
    let m = world.machine("desk");
    m.set_sync("offline", json!({"why":"network down"}));
    let before = files(&m.dir.0);
    let (out, ok) = m.run(&m.demo, &["inbox"], "");
    assert!(
        ok && out.starts_with("The local notes may be incomplete."),
        "{out}"
    );
    assert!(
        out.contains("network down") && out.contains("Unknown whether"),
        "{out}"
    );
    assert!(!out.contains("No open requests"));
    assert_eq!(files(&m.dir.0), before);
}

#[test]
fn a_fetched_but_unapplied_change_does_not_read_as_an_empty_inbox() {
    let world = World::new();
    let m = world.machine("desk");
    git(
        &m.notes,
        &["commit", "-qm", "upstream only", "--allow-empty"],
    );
    git(
        &m.notes,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git(&m.notes, &["update-ref", "HEAD", "HEAD^"]);
    let (out, ok) = m.run(&m.demo, &["inbox"], "");
    assert!(
        ok && out.contains("missing 1 known upstream") && out.contains("Unknown whether"),
        "{out}"
    );
}

#[test]
fn warnings_precede_visible_requests_and_include_the_unpublished_count() {
    let world = World::new();
    let m = world.machine("desk");
    assert!(m.bash("s1", NEW).1);
    assert!(
        m.bash(
            "s1",
            "astrolabe effort save --waits-for \"owner: which ink?\""
        )
        .1
    );
    m.set_sync("push-failed", json!({"why":"connection lost"}));
    let (out, ok) = m.run(&m.demo, &["inbox"], "");
    let (warnings, requests) = out.split_once("Needs you (1)").unwrap();
    assert!(ok && warnings.contains("not yet pushed"), "{out}");
    assert_eq!(warnings.matches("connection lost").count(), 1);
    assert!(requests.contains("which ink?"));
    write(&m.state().join("sync.json"), "{");
    let (out, ok) = m.run(&m.demo, &["inbox"], "");
    assert!(
        ok && out.contains("Couldn't read the notes sync record"),
        "{out}"
    );
}
