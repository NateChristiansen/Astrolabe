//! Pure validation of saved prose, domain values and plan sections.
use crate::effort::EffortFile;

pub(super) const STATUSES: [&str; 7] = [
    "proposed",
    "ready",
    "active",
    "review",
    "blocked",
    "done",
    "abandoned",
];

pub(super) use crate::effort::{AUTHORITIES, DEFAULT_INVOLVEMENT, INVOLVEMENTS};

/// Current state is three short paragraphs the owner reads; past this it's a report.
pub(super) const CURRENT_WORDS: usize = 150;

/// A journal line is one or two sentences, aimed at 25 words; past this it rambles.
pub(super) const JOURNAL_WORDS: usize = 40;
pub(super) fn one_of(key: &str, value: &str, allowed: &[&str]) -> Result<String, String> {
    allowed
        .contains(&value)
        .then(|| value.to_owned())
        .ok_or_else(|| format!("--{key} {value:?} isn't one of {}", allowed.join(", ")))
}

/// The body as a Current state: plain paragraphs, trimmed. A `**Label:**` line is refused,
/// because the labelled form read as a form and pushed the text into fragments; a long one
/// is refused because the owner reads it. A body that opens with its own `## Current state`
/// heading is taken as that section. A section after the first paragraph stays a section of
/// the note, but one the note would then hold twice is refused: a second Current state, Plan
/// or Decisions made every read of the note fail (effort 494).
pub(super) fn as_current(body: &str) -> Result<String, String> {
    // The heading as the note's reader takes it: `## ` and the name, trimmed.
    fn heading(l: &str) -> Option<&str> {
        l.strip_prefix("## ").map(str::trim)
    }
    let body = body.trim();
    let current = match body.split_once('\n') {
        Some((first, rest)) if heading(first) == Some("Current state") => rest.trim(),
        None if heading(body) == Some("Current state") => "",
        _ => body,
    };
    if current.is_empty() {
        return Err("the body has a Current state heading and nothing under it; the heading is added for you, so give just the text. Nothing was written".to_owned());
    }
    let lines: Vec<&str> = current.lines().collect();
    let fenced = crate::effort::fence_mask(lines.iter().copied());
    let mut seen = Vec::new();
    for (line, in_fence) in lines.iter().zip(fenced) {
        let Some(name) = heading(line).filter(|_| !in_fence) else {
            continue;
        };
        if name == "Current state" {
            return Err("the body holds a `## Current state` heading after its first line, so the note would have that section twice. Open the body with it or leave it out: the heading is added for you. Nothing was written".to_owned());
        }
        if matches!(name, "Plan" | "Decisions") && seen.contains(&name) {
            return Err(format!(
                "the body holds `## {name}` twice, and a note has one. Give it once. Nothing was written"
            ));
        }
        seen.push(name);
    }
    let current = current.to_owned();
    let probe = EffortFile {
        current: current.clone(),
        ..Default::default()
    };
    if let Some(line) = probe.labelled_line() {
        return Err(format!(
            "Current state is plain paragraphs now, no **Label:** lines ({line}): where it stands, then what was decided and why, then what's next and what isn't checked. Nothing was written"
        ));
    }
    let words = current.split_whitespace().count();
    if words > CURRENT_WORDS {
        return Err(format!(
            "Current state is {words} words; the owner reads it, so keep it under {CURRENT_WORDS} (three short paragraphs). Nothing was written"
        ));
    }
    Ok(current)
}

/// A wait on the owner puts the record under Needs you, so it has to be theirs to act on. A
/// tool can't tell what a wait means, but two shapes it can: a dispatched worker's, whose
/// question goes to its dispatcher and which no reply would clear; and one that leads with
/// "look", the form the session text taught, which names nothing to decide (a quarter of
/// every owner wait saved before 2026-11-09, half of them with a decision buried further in).
/// An effort the owner gave an agent directly isn't a worker's and can wait on them.
pub(super) fn check_wait(wait: &str, worker: Option<&str>) -> Result<(), String> {
    let Some(ask) = wait.strip_prefix("owner:") else {
        return Ok(());
    };
    if let Some(record) = worker {
        return Err(format!(
            "this session is a worker under {record}, bound with --worker, so its effort doesn't go under Needs you: a question goes to the dispatcher, who settles it or puts it to the owner on its own record. If it blocks the work, save with --waits-for \"dispatcher: <question>\" and tell the dispatcher now; if it doesn't, put it in Current state's last paragraph and your report. Nothing was written"
        ));
    }
    let words: Vec<String> = ask
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .take(5)
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // A "please" ahead of it is the same ask. The word itself, never one it starts ("looks
    // good to land?", "lookup table or a match?"), and after "take" or "have" within the
    // few words a look takes ("take a look", "have a quick look", "take another look").
    let words = match words[..] {
        ["please", ..] => &words[1..],
        _ => &words[..],
    };
    let look = match words {
        [] | ["look", ..] => true,
        ["take" | "have", rest @ ..] => rest.iter().take(3).any(|w| *w == "look"),
        _ => false,
    };
    if look {
        return Err(format!(
            "--waits-for \"{wait}\" doesn't say what the owner should decide or do, so it can't go under Needs you. Lead with the decision or action and say where to see it, as in \"owner: land the export fix on main? 4 seconds instead of 30, on branch export-batch\". If nothing needs them now, leave --waits-for off or name what it does wait on. Nothing was written"
        ));
    }
    Ok(())
}

/// What a save says when it puts a record under Needs you: the five things the column was
/// used for that weren't the owner's to act on (2026-11-09), at the one moment the agent is
/// deciding, where the session's start text has no room for them.
pub(super) fn needs_you_note(record: &str, wait: &str) -> String {
    let mut record = record.to_owned();
    if let Some(first) = record.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let ask = wait.strip_prefix("owner:").unwrap_or(wait).trim();
    format!(
        "{record} now shows under Needs you as \"{ask}\". That column is for a decision or action the owner can take now that the notes don't already settle. A follow-up, a courtesy look, work they've planned for later, a wait on an event and a hold they asked for aren't that: if this is one, save again with --waits-for \"\" or with what it really waits on, and put it in Current state's last paragraph."
    )
}

/// What a save says when it leaves a record in review without naming its wait: the board
/// shows it under "Wait not named", and the forms that put it with a reviewer or a landing.
/// A worker's effort never waits on the owner, so it isn't offered that one.
pub(super) fn unnamed_review_note(record: &str, worker: bool) -> String {
    let mut record = record.to_owned();
    if let Some(first) = record.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let owner = if worker {
        ""
    } else {
        ", or \"owner: <what to decide>\" for the owner's look"
    };
    format!(
        "{record} is in review without naming what it waits for, so the board shows it under \"Wait not named\". Name it with --waits-for: \"<who>: review\" for a reviewer, \"<who>: land\" for a landing{owner}."
    )
}

/// Closing words that say where the work stands: the board shows that.
pub(super) const STATUS_WORDS: [&str; 9] = [
    "merged",
    "landed",
    "done",
    "pushed",
    "shipped",
    "blocked",
    "abandoned",
    "merging",
    "unmerged",
];

/// A journal line the owner would write: one or two sentences on the change itself. The
/// refusals are the shapes sessions wrote with the rule alone (2026-11-05: nine of seventeen
/// lines); each says what to write instead, as the label-line refusal on Current state does.
pub(super) fn check_journal(text: &str) -> Result<(), String> {
    if text.lines().count() > 1 {
        return Err("a journal line is one line".to_owned());
    }
    let words = text.split_whitespace().count();
    if words > JOURNAL_WORDS {
        return Err(format!(
            "the journal line is {words} words; aim for 25, at most {JOURNAL_WORDS}: what changed, as the owner would say it. Nothing was written"
        ));
    }
    let sentences = journal_sentences(text);
    if sentences.len() > 2 {
        return Err(format!(
            "the journal line is {} sentences; two at most, the change and its why. Nothing was written",
            sentences.len()
        ));
    }
    if let Some(last) = sentences.last() {
        let closing: Vec<String> = last
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_ascii_lowercase()
            })
            .filter(|w| !w.is_empty())
            .collect();
        if !closing.is_empty()
            && closing.len() <= 3
            && closing
                .iter()
                .all(|w| w == "and" || STATUS_WORDS.contains(&w.as_str()))
        {
            return Err(format!(
                "the line ends with \"{}\", which says where the work stands; that's the effort's status, already on the board, so drop it and keep the change. Nothing was written",
                last.trim()
            ));
        }
    }
    if let Some(file) = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && !"/.~".contains(c)))
        .find(|w| looks_like_a_file(w))
    {
        return Err(format!(
            "the line names a file ({file}); the owner reads things, not paths, so say what it is. Nothing was written"
        ));
    }
    if text.to_ascii_lowercase().contains("the owner") {
        return Err(
            "the line says \"the owner\"; the journal is in their words, so say I or my. Nothing was written"
                .to_owned(),
        );
    }
    Ok(())
}

/// Sentences end at a full stop, question or exclamation mark before a space and a capital,
/// so "Astra. viral-studio" and "about 1.5 s" stay one sentence.
pub(super) fn journal_sentences(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..b.len() {
        if matches!(b[i], b'.' | b'!' | b'?')
            && b.get(i + 1) == Some(&b' ')
            && b.get(i + 2).is_some_and(u8::is_ascii_uppercase)
        {
            out.push(&text[start..=i]);
            start = i + 2;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// A word that is a path or a file name: two slashes, a slash with a dot or a root beside
/// it, or a code or document extension. "and/or" and "Mac/PC" are words.
pub(super) fn looks_like_a_file(word: &str) -> bool {
    const EXTENSIONS: [&str; 22] = [
        "md", "rs", "cs", "gd", "js", "mjs", "ts", "json", "toml", "yaml", "yml", "py", "sh",
        "ps1", "txt", "html", "css", "tscn", "tres", "cfg", "ini", "lock",
    ];
    if word.matches('/').count() > 1
        || (word.contains('/') && (word.contains('.') || word.starts_with(['/', '~', '.'])))
    {
        return true;
    }
    word.rsplit_once('.').is_some_and(|(name, ext)| {
        name.chars().last().is_some_and(char::is_alphanumeric) && EXTENSIONS.contains(&ext)
    })
}

/// Plan headings shifted together so the top level lands at `###`: the effort file's
/// sections are read by `## `, and a plan file's own `# ` title would read as a second
/// document. Lines inside a code fence, line endings and indentation stay as they are.
pub(super) fn shift_plan_headings(plan: &str) -> (String, bool) {
    let level = |l: &str| {
        let n = l.bytes().take_while(|b| *b == b'#').count();
        let rest = l[n..].trim_end_matches('\r');
        (n > 0 && (rest.is_empty() || rest.starts_with(' '))).then_some(n)
    };
    // Each line with its heading level, or none inside a code fence.
    let fenced = crate::effort::fence_mask(plan.split('\n'));
    let lines: Vec<(&str, Option<usize>)> = plan
        .split('\n')
        .zip(fenced)
        .map(|(l, in_fence)| (l, (!in_fence).then(|| level(l)).flatten()))
        .collect();
    let Some(min) = lines.iter().filter_map(|(_, n)| *n).min() else {
        return (plan.to_owned(), false);
    };
    if min == 3 {
        return (plan.to_owned(), false);
    }
    let out = lines
        .iter()
        .map(|(l, n)| match n {
            Some(n) => format!("{}{}", "#".repeat(n + 3 - min), &l[*n..]),
            None => (*l).to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    (out, true)
}

/// The body apart from a plan it carries after a `## Plan` line: Codex keeps no plan file,
/// so the plan rides in the one heredoc, below the Current state fields.
pub(super) fn split_plan(body: Option<&str>) -> (Option<String>, Option<String>, bool) {
    let Some(body) = body else {
        return (None, None, false);
    };
    let mut lines = body.lines();
    let current: Vec<&str> = lines
        .by_ref()
        .take_while(|l| l.trim() != "## Plan")
        .collect();
    let plan: Vec<&str> = lines.collect();
    let part = |lines: &[&str]| {
        let text = lines.join("\n");
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let marked = body.lines().any(|l| l.trim() == "## Plan");
    let plan = marked.then(|| part(&plan)).flatten();
    (part(&current), plan, marked)
}

#[cfg(test)]
mod plan_heading_tests {
    use super::shift_plan_headings;

    #[test]
    fn headings_shift_together_and_fences_and_blank_ones_are_handled() {
        assert_eq!(
            shift_plan_headings("# T\n\n## A\n### B\n#not\n"),
            ("### T\n\n#### A\n##### B\n#not\n".to_owned(), true)
        );
        assert_eq!(
            shift_plan_headings("#### Only\n##### deep"),
            ("### Only\n#### deep".to_owned(), true)
        );
        assert_eq!(
            shift_plan_headings("### fine\n```sh\n# comment\n```\n#### sub"),
            (
                "### fine\n```sh\n# comment\n```\n#### sub".to_owned(),
                false
            )
        );
        assert_eq!(
            shift_plan_headings("## A\n~~~\n# in fence\n~~~\n"),
            ("### A\n~~~\n# in fence\n~~~\n".to_owned(), true)
        );
        // A longer fence isn't closed by a shorter one, nor by the other character.
        assert_eq!(
            shift_plan_headings("## A\n````md\n```\n# still in\n~~~\n# still in\n````\n# out"),
            (
                "#### A\n````md\n```\n# still in\n~~~\n# still in\n````\n### out".to_owned(),
                true
            )
        );
        assert_eq!(
            shift_plan_headings("#\r\n#### Steps\r\n"),
            ("###\r\n###### Steps\r\n".to_owned(), true)
        );
        assert_eq!(
            shift_plan_headings("no headings"),
            ("no headings".to_owned(), false)
        );
        assert_eq!(shift_plan_headings(""), (String::new(), false));
    }
}

/// `--issue 5`, `--issue ROU-12` or `--issue "5, ROU-12"`: the GitHub issues (by number) and
/// Linear issues (by ID) this effort answers, kept as `5, ROU-12`.
pub(super) fn issues(value: &str) -> Result<String, String> {
    let mut kept = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if let Some(id) = linear_id(part) {
            kept.push(id);
            continue;
        }
        let n = part.trim_start_matches('#');
        if n.is_empty()
            || !n.bytes().all(|b| b.is_ascii_digit())
            || n.trim_start_matches('0').is_empty()
        {
            return Err(format!(
                "--issue {value:?} isn't a list of issue numbers or Linear IDs, as in `--issue 5`, `--issue ROU-12` or `--issue \"5, ROU-12\"`"
            ));
        }
        kept.push(n.trim_start_matches('0').to_owned());
    }
    Ok(kept.join(", "))
}

/// A Linear issue ID such as `ROU-12`, the way Linear prints it: a team key (a letter, then
/// letters or digits), a hyphen, and the issue's number. Upper-cased, with the number's
/// leading zeros dropped; `None` for anything else, a GitHub number included.
pub(crate) fn linear_id(s: &str) -> Option<String> {
    let (key, n) = s.split_once('-')?;
    let key_ok = key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.bytes().all(|b| b.is_ascii_alphanumeric());
    let n_ok = n.bytes().all(|b| b.is_ascii_digit()) && !n.trim_start_matches('0').is_empty();
    (key_ok && n_ok).then(|| format!("{}-{}", key.to_ascii_uppercase(), n.trim_start_matches('0')))
}

/// Whether upper-cased text right before a Linear ID makes it a partial landing: `PART OF`,
/// with any spacing, on the ID's own line, also ahead of a list, as in
/// `part of ROU-12, ROU-13 and ROU-14`.
fn partial(before: &str) -> bool {
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_uppercase()
    };
    let listed = |w: &&str| matches!(bare(w).as_str(), "" | "AND") || linear_id(&bare(w)).is_some();
    let before = before.rsplit('\n').next().unwrap_or_default();
    let mut words = before.split_whitespace().rev().skip_while(listed);
    before.ends_with(char::is_whitespace)
        && words.next() == Some("OF")
        && words.next().is_some_and(|w| bare(w) == "PART")
}

/// Whether a commit message names Linear issue `id` as a whole word, in any case. Linear
/// links a merge request by the ID in its title and closes the issue when it merges; a
/// squash or merge commit carries that title, so naming the ID is what reaching main means.
/// `part of ROU-12` doesn't count: Linear links that merge and leaves the issue open. Nor
/// does the ID in a merge commit's branch name, when the same message calls it a part.
pub(crate) fn names(message: &str, id: &str) -> bool {
    let text = message.to_ascii_uppercase();
    let mark = id.to_ascii_uppercase();
    let (mut part, mut branch) = (false, false);
    let mut from = 0;
    while let Some(at) = text[from..].find(&mark).map(|i| i + from) {
        from = at + mark.len();
        let before = text[..at].chars().next_back();
        let after = text[from..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if word(before) || word(after) {
            continue;
        }
        let line = text[..at].rsplit('\n').next().unwrap_or_default();
        if partial(&text[..at]) {
            part = true;
        } else if line.starts_with("MERGE BRANCH '") {
            branch = true;
        } else {
            return true;
        }
    }
    branch && !part
}

/// GitHub's closing keywords: one of these, an optional colon, then `#N`, closes issue N
/// when the commit reaches the default branch.
const CLOSING: [&str; 9] = [
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// Whether a commit message closes issue `n` in its own repo.
pub(crate) fn closes(message: &str, n: &str) -> bool {
    let text = message.to_ascii_lowercase();
    let mark = format!("#{n}");
    let mut from = 0;
    while let Some(at) = text[from..].find(&mark).map(|i| i + from) {
        from = at + mark.len();
        if text[from..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let before = text[..at].trim_end();
        let before = before.strip_suffix(':').unwrap_or(before).trim_end();
        let hit = CLOSING.iter().any(|word| {
            before.strip_suffix(word).is_some_and(|rest| {
                rest.is_empty() || !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_')
            })
        });
        if hit {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(n: usize) -> String {
        vec!["word"; n].join(" ")
    }

    fn refusal(result: Result<impl std::fmt::Debug, String>) -> String {
        result.expect_err("refused")
    }

    #[test]
    fn current_state_is_short_plain_paragraphs() {
        let why = refusal(as_current(&words(151)));
        assert!(
            why.contains("151 words") && why.contains("under 150"),
            "{why}"
        );
        assert!(why.contains("Nothing was written"), "{why}");
        assert_eq!(as_current(&words(150)).unwrap(), words(150));
        assert_eq!(
            as_current("  where it stands\n\n").unwrap(),
            "where it stands"
        );
        let why = refusal(as_current("**Status:** active"));
        assert!(why.contains("no **Label:** lines"), "{why}");
        assert!(why.contains("Nothing was written"), "{why}");
    }

    /// Effort 494: the body's own Current state heading is the section, written once.
    #[test]
    fn a_current_state_heading_opening_the_body_is_the_section() {
        assert_eq!(
            as_current("## Current state\r\nWhere it stands.\n").unwrap(),
            "Where it stands."
        );
        for body in ["## Current state", "## Current state\n\n"] {
            let why = refusal(as_current(body));
            assert!(why.contains("nothing under it"), "{why}");
        }
        let why = refusal(as_current("Where it stands.\n\n## Current state \nAgain."));
        assert!(why.contains("that section twice"), "{why}");
        let why = refusal(as_current(
            "Where it stands.\n## Decisions\n- chose X\n## Decisions\n- chose Y",
        ));
        assert!(why.contains("`## Decisions` twice"), "{why}");
        // One section after the first paragraph stays the note's, and a fenced heading is text.
        for body in [
            "Where it stands.\n\n## Plan\n1. Cap it.",
            "Where it stands.\n~~~\n## Current state\n~~~",
        ] {
            assert_eq!(as_current(body).unwrap(), body);
        }
    }

    /// Catches: a wait on the owner that only asks them to look, the form the session text
    /// used to teach, including behind another word or with nothing in it; while a decision
    /// that starts like one, and a look someone else is asked for, go through.
    #[test]
    fn an_owner_wait_must_name_a_decision_not_a_look() {
        for wait in [
            "owner: look at the plan",
            "owner: Look at the branch and land it",
            "owner: take a look at the result",
            "owner: have a look",
            "owner: look",
            "owner: please look at the PR",
            "owner: Please take a look at the PR",
            "owner: have a quick look",
            "owner: take another look at the branch",
            "owner:",
            "owner: ",
        ] {
            let why = refusal(check_wait(wait, None));
            assert!(
                why.contains(&format!(
                    "--waits-for \"{wait}\" doesn't say what the owner should decide or do"
                )) && why.contains("Lead with the decision or action and say where to see it")
                    && why.contains("Nothing was written"),
                "{wait:?}: {why}"
            );
        }
        for wait in [
            "owner: land it on main? 4 seconds instead of 30, on branch export-batch",
            "owner: lookup table or a match, both measured",
            "owner: looks good to land on main?",
            "owner: lookup table A or B?",
            "owner: have the export take a path, or look it up from the config?",
            "dispatcher: look at the branch",
            "the nightly build",
        ] {
            assert_eq!(check_wait(wait, None), Ok(()), "{wait}");
        }
    }

    /// Catches: a dispatched worker putting its effort under Needs you, where no reply clears
    /// it, while its wait on the dispatcher goes through.
    #[test]
    fn a_worker_waits_on_its_dispatcher_not_the_owner() {
        let ask = "owner: batch the rows or stream them? both pass, batching is 4 seconds faster";
        let why = refusal(check_wait(ask, Some("effort 1")));
        assert!(
            why.contains("bound with --worker")
                && why.contains("--waits-for \"dispatcher: <question>\"")
                && why.contains("Nothing was written"),
            "{why}"
        );
        assert_eq!(
            check_wait("dispatcher: review and land", Some("effort 1")),
            Ok(())
        );
        assert_eq!(check_wait(ask, None), Ok(()));
    }

    #[test]
    fn journal_lines_refuse_the_shapes_sessions_wrote() {
        let why = refusal(check_journal(&words(41)));
        assert!(
            why.contains("41 words") && why.contains("aim for 25"),
            "{why}"
        );
        assert!(check_journal(&words(40)).is_ok());
        assert!(refusal(check_journal("two\nlines")).contains("one line"));
        for (line, why) in [
            (
                "Landed the ink smoothing helper. Merged.",
                "where the work stands",
            ),
            (
                "Strokes stop splitting across frames. Dropped the stand-in. Merged and pushed.",
                "3 sentences",
            ),
            (
                "Chat replies drift without voice.md at start.",
                "names a file (voice.md)",
            ),
            (
                "Replies lose the owner's voice without the voice note.",
                "the owner",
            ),
            (
                "Moved the hook script out of src/hooks/old and it fires again.",
                "names a file",
            ),
        ] {
            let out = refusal(check_journal(line));
            assert!(
                out.contains(why) && out.contains("Nothing was written"),
                "{line}: {out}"
            );
        }
        // A name after a full stop, a decimal, a slash between words and a status word inside
        // a sentence are not those shapes.
        for line in [
            "Audited the notes with Astra: five wrong facts gone. viral-studio is cloned and registered.",
            "Cut the boot to about 1.5 s. Dropped the stand-in and send-ahead.",
            "Deleted 22 landed branches on the Mac/PC pair, keeping the old Windows branch with an unmerged commit.",
        ] {
            assert_eq!(check_journal(line), Ok(()), "{line}");
        }
    }

    #[test]
    fn sentences_end_before_a_capital_and_files_need_a_path_or_extension() {
        assert_eq!(
            journal_sentences("Cut it to 1.5 s. Then more! Why? done"),
            vec!["Cut it to 1.5 s.", "Then more!", "Why? done"]
        );
        assert_eq!(
            journal_sentences("Astra. viral-studio stays"),
            vec!["Astra. viral-studio stays"]
        );
        assert_eq!(journal_sentences("Ends. "), vec!["Ends. "]);
        assert!(journal_sentences("").is_empty());
        for word in [
            "voice.md",
            "src/hooks/old",
            "/etc",
            "~/x",
            "./run",
            "a/b.c",
            "Cargo.lock",
        ] {
            assert!(looks_like_a_file(word), "{word}");
        }
        for word in ["and/or", "Mac/PC", "1.5", "e.g", "md", ".md", "done."] {
            assert!(!looks_like_a_file(word), "{word}");
        }
    }

    #[test]
    fn issue_lists_are_numbers() {
        assert_eq!(issues("5").unwrap(), "5");
        assert_eq!(issues("#3, 07").unwrap(), "3, 7");
        for bad in ["", "five", "5,", "0", "5 7", "-1"] {
            assert!(issues(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn issue_lists_take_linear_ids_beside_numbers() {
        assert_eq!(issues("ROU-12").unwrap(), "ROU-12");
        assert_eq!(issues("rou-012, #5").unwrap(), "ROU-12, 5");
        for bad in [
            "ROU-", "-12", "ROU-0", "R OU-12", "1RO-12", "ROU-12a", "ROU_12",
        ] {
            assert!(issues(bad).is_err(), "{bad}");
        }
        assert_eq!(linear_id("5"), None);
    }

    #[test]
    fn a_linear_id_is_named_as_a_whole_word() {
        for yes in [
            "ROU-12 Smooth ink",
            "feat: rou-12 smooth ink",
            "Merge branch 'feat/ROU-12-ink' into 'main'",
            "Smooth ink (ROU-12)",
        ] {
            assert!(names(yes, "ROU-12"), "{yes}");
        }
        for no in ["ROU-123 Smooth ink", "XROU-12", "ROU-1 and ROU-2", "ROU12"] {
            assert!(!names(no, "ROU-12"), "{no}");
        }
        // A partial landing leaves the issue open, unless the message also names it plainly.
        for no in [
            "feat: part of ROU-12 ink",
            "(Part  of rou-12) ink",
            "feat: part of ROU-11, ROU-12 ink",
            "feat: part of ROU-11 and ROU-12",
            "Merge branch 'rou-12-ink' into 'main'\n\nfeat: part of ROU-12 ink",
        ] {
            assert!(!names(no, "ROU-12"), "{no}");
        }
        for yes in [
            "part of ROU-12\n\nCloses ROU-12",
            "Merge branch 'part-of-ink' into 'main'\n\nROU-12 ink",
            "part of ROU-11\nROU-12 ink",
            "part of ROU-11, finishes ROU-12",
            "counterpart of ROU-12",
            "end of ROU-12",
        ] {
            assert!(names(yes, "ROU-12"), "{yes}");
        }
    }

    #[test]
    fn closing_keywords_match_github_forms_only() {
        for yes in [
            "Fixes #5",
            "fix #5",
            "CLOSES: #5",
            "body\n\nResolved #5.",
            "Fixes #5\nFixes #6",
        ] {
            assert!(closes(yes, "5"), "{yes}");
        }
        for no in [
            "See #5",
            "Fixes #55",
            "prefixes #5",
            "Fixes #5a",
            "Fixes 5",
            "Refs #5, fixes #6",
        ] {
            assert!(!closes(no, "5"), "{no}");
        }
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;

    #[test]
    fn the_session_texts_example_is_a_current_state_the_save_accepts() {
        let example = crate::activate::SHAPE
            .split("Like this, at done:\n")
            .nth(1)
            .unwrap();
        let body: Vec<&str> = example
            .lines()
            .map(|l| l.strip_prefix("  ").unwrap_or(l))
            .collect();
        let body = body.join("\n");
        assert_eq!(body.split("\n\n").count(), 3, "{body}");
        as_current(&body).unwrap();
    }
}
