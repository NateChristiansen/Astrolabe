//! A text view of the board for chat. Reading it never starts the server or a sync.
use super::render::{file_url, stamp_ms};
use crate::board::{BoardData, EffortRow, ReviewWait, review_wait, rows_with_warnings};
use crate::notes::Notes;
use std::cmp::Reverse;
use std::path::Path;

pub fn inbox(notes: &Notes) -> String {
    let rows = rows_with_warnings(notes, None, false, notes.inbox_warnings());
    render_inbox(&rows, &notes.root)
}

/// Also takes a recorded board. Use only its evidence, even for a note still on disk.
pub fn render_inbox(rows: &BoardData, root: &Path) -> String {
    let mut requests = Vec::new();
    let mut checks = Vec::new();
    for row in rows.efforts.iter().chain(&rows.initiative_attention) {
        match row.status.as_deref() {
            Some("done" | "abandoned") => continue,
            _ if row.needs_owner => requests.push(row),
            Some("review")
                if row.missed.is_some()
                    || review_wait(row.waits_for.as_deref().unwrap_or_default())
                        == ReviewWait::Unnamed =>
            {
                checks.push(row);
            }
            _ => {}
        }
    }

    let mut lines = Vec::new();
    if !rows.notes.is_empty() {
        lines.push("The local notes may be incomplete.".to_owned());
        lines.extend(rows.notes.iter().map(|warning| format!("- {warning}")));
        lines.push(String::new());
    }
    if requests.is_empty() {
        lines.push(
            if rows.notes.is_empty() {
                "No open requests in this local copy. Other machines haven't been checked."
            } else {
                "Unknown whether anything needs you. No requests are visible in this copy."
            }
            .to_owned(),
        );
    } else {
        lines.push(format!("Needs you ({}) · local notes", requests.len()));
        list(&mut lines, requests, root);
    }
    if !checks.is_empty() {
        lines.push(format!("\nReviews to check ({})", checks.len()));
        list(&mut lines, checks, root);
    }
    lines.join("\n")
}

fn list(lines: &mut Vec<String>, mut rows: Vec<&EffortRow>, root: &Path) {
    rows.sort_by_key(|r| Reverse(r.updated.as_deref().and_then(stamp_ms)));
    for row in rows {
        let title = row.title.as_deref().unwrap_or("Untitled");
        let wait = row.waits_for.as_deref().unwrap_or_default();
        let reason = if row.needs_owner {
            wait.strip_prefix("owner:").unwrap_or(wait).trim()
        } else {
            row.missed
                .as_deref()
                .unwrap_or("No reviewer or landing named.")
        };
        lines.push(format!("- {title} · {reason}"));
        // A later save can keep the original wait. Neither its time nor its author
        // establishes who first asked, or which chat can still answer.
        let when = row.updated.as_deref().unwrap_or("at an unknown time");
        let who = row
            .saved_by
            .as_deref()
            .map_or_else(|| " · saver unknown".to_owned(), |who| format!(" by {who}"));
        let note = row.file.as_deref().map_or_else(
            || "note unavailable".to_owned(),
            |file| format!("[note]({})", file_url(&root.join(file))),
        );
        lines.push(format!("  Last saved {when}{who} · {note}"));
    }
}
