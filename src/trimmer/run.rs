//! The trimmer on the real PC, as the Optimize tab and the command line use
//! it: changes that need no admin rights are made here, the rest are handed
//! to the helper.

use std::path::Path;

use super::catalog::{Catalog, Tier};
use super::helper::{self, Reply, Request};
use super::journal::{Journal, Record};
use super::windows::{self, Windows};
use super::{Refusal, Row, Trimmer};
use crate::pill::fullscreen;
use crate::settings::Baseline;

/// Whether a full-screen program, such as a game, is in front. Nothing is
/// changed and no permission prompt is raised while one is.
pub fn full_screen_in_front() -> bool {
    fullscreen::should_hide(fullscreen::read(0))
}

/// What a batch of requests came to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Done {
    /// What was done, one line per item.
    pub lines: Vec<String>,
    /// What could not be done, one line per item.
    pub failures: Vec<String>,
}

impl Done {
    fn take(&mut self, reply: Reply) {
        self.lines.extend(reply.lines);
        self.failures.extend(reply.error);
    }
}

/// The trimmer for this PC with the journal in `data_dir`.
pub fn open<'a>(catalog: &'a Catalog, data_dir: &Path) -> Trimmer<'a, Windows> {
    Trimmer::new(catalog, Windows, Journal::in_data_folders(data_dir))
}

/// Carries out `requests`: here where that is allowed, through the helper
/// where it is not. The helper is started at most once.
pub fn carry_out(data_dir: &Path, requests: &[Request]) -> Done {
    let catalog = Catalog::shipped();
    let mut trimmer = open(&catalog, data_dir);
    let mut done = Done::default();

    // "Restore everything" becomes one revert per changed item, latest
    // first, so that each can go wherever it has to.
    let mut singles = Vec::new();
    for request in requests {
        match request {
            Request::RestoreAll => {
                let mut ids: Vec<String> = trimmer
                    .journal
                    .outstanding()
                    .into_iter()
                    .map(|(id, _)| id.to_owned())
                    .collect();
                ids.reverse();
                singles.extend(ids.into_iter().map(Request::Revert));
            }
            other => singles.push(other.clone()),
        }
    }

    let mut for_helper = Vec::new();
    for request in singles {
        let (id, result) = match &request {
            Request::Apply(id) => (id, trimmer.apply(id)),
            Request::Revert(id) => (id, trimmer.revert(id)),
            Request::RestoreAll | Request::Report => {
                done.take(helper::carry_out(&mut trimmer, &request));
                continue;
            }
        };
        if result == Err(Refusal::NeedsHelper) {
            for_helper.push(request);
        } else {
            done.take(helper::reply_for(id, result));
        }
    }

    if !for_helper.is_empty() {
        let (replies, error) = helper::ask(&for_helper);
        replies.into_iter().for_each(|reply| done.take(reply));
        done.failures.extend(error);
    }
    // What was done with admin rights is recorded where only administrators
    // can write. The copies in the owner's folders take it in as well, for
    // when that one is lost and for a version that does not know of it.
    let _ = Journal::in_data_folders(data_dir).copy_protected();
    done
}

/// The process counts and the baseline, one line each, as `--dump-trimmer`
/// starts. `owner_apps` names the owner's apps for the background count.
pub fn process_lines(owner_apps: &[String], baseline: &Baseline) -> Vec<String> {
    let mut lines = match windows::process_count(owner_apps) {
        Some(count) => vec![
            format!(
                "background processes: {} (every process except your open apps and what they started)",
                count.background
            ),
            format!(
                "session 0 processes: {} (Windows and services)",
                count.system
            ),
            format!(
                "total processes: {} (moves with what is open; not compared with anything)",
                count.total
            ),
        ],
        None => vec!["processes: could not be counted".to_owned()],
    };
    lines.push(format!(
        "baseline: {} background processes, {}",
        baseline.figure(),
        baseline.source()
    ));
    lines
}

/// What `--trimmer-take-baseline` makes the baseline: the background count
/// now, measured today. `None` if the processes could not be counted.
pub fn take_baseline(owner_apps: &[String]) -> Option<Baseline> {
    windows::process_count(owner_apps).map(|count| Baseline {
        background: count.background,
        taken: windows::today(),
        estimated: false,
    })
}

/// Everything `--dump-trimmer` prints: the process counts against the
/// baseline, each catalog item's state on this PC, and where the journal
/// and the helper stand. Changes nothing.
pub fn dump(data_dir: &Path, owner_apps: &[String], baseline: &Baseline) -> Vec<String> {
    let catalog = Catalog::shipped();
    let trimmer = open(&catalog, data_dir);
    let mut lines = process_lines(owner_apps, baseline);
    lines.push(format!(
        "helper: {}; restore point: {}; this process has admin rights: {}",
        if helper::is_installed() {
            "set up"
        } else {
            "not set up"
        },
        if trimmer.journal.has_restore_point() {
            "on record"
        } else {
            "none yet"
        },
        windows::is_elevated()
    ));
    lines.push(String::new());
    for row in trimmer.scan() {
        lines.push(row_line(&row));
    }
    lines.push(String::new());
    lines.push(format!(
        "protected, never changed: {}",
        catalog.protected.join(", ")
    ));
    lines
}

/// One catalog item and its state, as a line of the dump.
fn row_line(row: &Row<'_>) -> String {
    let value = match &row.state {
        super::State::On(value) | super::State::Off(value) => value.describe(),
        super::State::Absent => "-".to_owned(),
        super::State::Unreadable(error) => error.clone(),
    };
    format!(
        "{:<28} {:<17} {:<5} {:<34} {:<24} {:<12} {}\n{:<28} if off: {}  Saves: {}.",
        row.item.id,
        row.item.target.kind_title(),
        row.item.tier.title(),
        row.state_text(),
        value,
        if row.item.target.needs_admin() {
            "admin helper"
        } else {
            "no admin"
        },
        row.item.name,
        "",
        row.item.if_off,
        row.item.saves,
    )
}

/// The ids a dry run or an apply-all covers: `recommended` (the default),
/// `all`, or the ids given.
pub fn chosen_ids(catalog: &Catalog, words: &[String]) -> Vec<String> {
    match words.first().map(String::as_str) {
        None | Some("recommended") => catalog
            .items
            .iter()
            .filter(|item| item.recommended)
            .map(|item| item.id.clone())
            .collect(),
        Some("all") => catalog.items.iter().map(|item| item.id.clone()).collect(),
        Some(_) => words.to_vec(),
    }
}

/// The reverts that undo one tier: every item of `tier` that Tiddy turned
/// off and has not put back, latest first.
pub fn tier_reverts(data_dir: &Path, tier: Tier) -> Vec<Request> {
    let catalog = Catalog::shipped();
    let journal = Journal::in_data_folders(data_dir);
    let mut ids: Vec<String> = journal
        .outstanding()
        .into_iter()
        .map(|(id, _)| id.to_owned())
        .filter(|id| catalog.get(id).is_some_and(|item| item.tier == tier))
        .collect();
    ids.reverse();
    ids.into_iter().map(Request::Revert).collect()
}

/// What a dry run prints. Changes nothing.
pub fn dry_run(data_dir: &Path, words: &[String]) -> Vec<String> {
    let catalog = Catalog::shipped();
    let trimmer = open(&catalog, data_dir);
    let steps = trimmer.plan(&chosen_ids(&catalog, words));
    let changes = steps
        .iter()
        .filter(|step| matches!(step.change, Ok(Some(_))))
        .count();
    let mut lines = vec![format!(
        "DRY RUN: nothing is changed. {changes} of {} items would change.",
        steps.len()
    )];
    if changes > 0 && !trimmer.journal.has_restore_point() {
        lines.push("A System Restore point would be made first.".to_owned());
    }
    lines.extend(steps.iter().map(super::Step::line));
    lines
}

/// The journal, one line per record.
pub fn journal_lines(data_dir: &Path) -> Vec<String> {
    let journal = Journal::in_data_folders(data_dir);
    let mut lines: Vec<String> = journal
        .records()
        .iter()
        .map(|record| match record {
            Record::Change {
                item,
                action,
                time,
                before,
                after,
            } => format!(
                "{time}  {action:?}  {item}: {} -> {}",
                before.describe(),
                after.describe()
            ),
            Record::RestorePoint { time, detail } => format!("{time}  RestorePoint  {detail}"),
        })
        .collect();
    let open: Vec<&str> = journal.outstanding().iter().map(|(id, _)| *id).collect();
    lines.push(format!(
        "{} records; still turned off by Tiddy: {}",
        journal.records().len(),
        if open.is_empty() {
            "nothing".to_owned()
        } else {
            open.join(", ")
        }
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dry_run_covers_the_recommended_items_unless_told_otherwise() {
        let catalog = Catalog::shipped();
        let recommended = chosen_ids(&catalog, &[]);
        assert!(!recommended.is_empty());
        assert!(recommended.len() < catalog.items.len());
        assert_eq!(
            chosen_ids(&catalog, &["recommended".to_owned()]),
            recommended
        );
        assert_eq!(
            chosen_ids(&catalog, &["all".to_owned()]).len(),
            catalog.items.len()
        );
        let one = vec!["startup.lghub".to_owned()];
        assert_eq!(chosen_ids(&catalog, &one), one);
    }
}
