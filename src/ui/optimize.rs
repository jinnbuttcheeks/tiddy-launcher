//! The state of the Optimize tab: what the trimmer found, which items are
//! ticked, and what Apply would do.
//!
//! A tick means "keep this off". Nothing is changed by ticking; Apply makes
//! the changes, and only on a second press.

use crate::settings::Baseline;
use crate::trimmer::helper::Request;
use crate::trimmer::{Row, State};
use crate::ui::screens::GridState;

/// One catalog item as the tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptimizeRow {
    pub id: String,
    pub name: String,
    /// What it is.
    pub what: String,
    /// What changes when it is off.
    pub if_off: String,
    pub saves: String,
    /// Its state in a few words.
    pub state_text: String,
    /// Whether it is on this PC.
    pub present: bool,
    /// Whether it starts by itself now.
    pub on: bool,
    /// Whether Tiddy turned it off and has not put it back.
    pub by_tiddy: bool,
    pub needs_admin: bool,
    /// Whether it is a Deep-tier item: opt-in, with something that breaks.
    pub deep: bool,
    /// Whether the owner wants it off.
    pub ticked: bool,
}

impl OptimizeRow {
    /// Makes the tab's row for a scanned item. Items that are off start
    /// ticked; items that are on start ticked when the catalog recommends
    /// turning them off.
    pub fn from_scan(row: &Row<'_>) -> Self {
        let present = matches!(row.state, State::On(_) | State::Off(_));
        let on = matches!(row.state, State::On(_));
        let deep = row.item.tier == crate::trimmer::catalog::Tier::Deep;
        Self {
            id: row.item.id.clone(),
            name: row.item.name.clone(),
            what: row.item.what.clone(),
            if_off: row.item.if_off.clone(),
            saves: row.item.saves.clone(),
            state_text: if deep {
                format!("Deep  ·  {}", row.state_text())
            } else {
                row.state_text()
            },
            present,
            on,
            by_tiddy: row.by_tiddy,
            needs_admin: row.item.target.needs_admin(),
            deep,
            ticked: present && (!on || row.by_tiddy || row.item.recommended),
        }
    }

    /// Whether ticking or unticking this row can lead to a change. An item
    /// that was already off before Tiddy is not Tiddy's to turn back on.
    pub fn can_change(&self) -> bool {
        self.present && (self.on || self.by_tiddy)
    }

    /// Why the tick cannot be changed, for a row where it cannot.
    fn fixed_reason(&self) -> &'static str {
        if self.present {
            "Already off before Tiddy; turn it on in Task Manager if you want it"
        } else {
            "Not on this PC"
        }
    }
}

/// A row below the items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptimizeAction {
    /// Make the ticked list real.
    Apply,
    /// Put back everything Tiddy turned off.
    UndoAll,
    /// Make the present background count the baseline. It changes nothing
    /// on the PC, so it needs no second press.
    TakeBaseline,
}

/// What a press of Accept comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accepted {
    /// Nothing more to do: a tick changed, or a second press is awaited.
    Nothing,
    /// Carry out these requests.
    Run(Vec<Request>),
    /// Make this background count the baseline.
    TakeBaseline(usize),
}

/// What the focus is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Item(usize),
    Action(OptimizeAction),
}

/// Everything the Optimize tab remembers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptimizeState {
    pub rows: Vec<OptimizeRow>,
    /// Focus and scroll of the list, which has one column.
    pub list: GridState,
    /// The action waiting for a second press, if any.
    pub confirming: Option<OptimizeAction>,
    /// True while changes are being made or the PC is being read.
    pub busy: bool,
    /// How many processes are running, as last counted.
    pub processes: Option<crate::trimmer::windows::ProcessCount>,
    /// Whether the admin helper is set up.
    pub helper_ready: bool,
    /// What the last Apply or undo came to.
    pub last_result: String,
}

impl OptimizeState {
    /// How many rows the list has: the items, then Apply, undo and taking
    /// the baseline.
    pub fn len(&self) -> usize {
        self.rows.len() + 3
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// What row `index` of the list is.
    pub fn entry(&self, index: usize) -> Option<Entry> {
        match index.checked_sub(self.rows.len()) {
            None => Some(Entry::Item(index)),
            Some(0) => Some(Entry::Action(OptimizeAction::Apply)),
            Some(1) => Some(Entry::Action(OptimizeAction::UndoAll)),
            Some(2) => Some(Entry::Action(OptimizeAction::TakeBaseline)),
            Some(_) => None,
        }
    }

    /// Takes in a fresh scan, keeping ticks the owner has changed.
    pub fn take_scan(&mut self, mut rows: Vec<OptimizeRow>) {
        for row in &mut rows {
            if let Some(old) = self.rows.iter().find(|old| old.id == row.id)
                && row.can_change()
                && old.can_change()
            {
                row.ticked = old.ticked;
            }
        }
        self.rows = rows;
        self.list.focus = self.list.focus.min(self.len() - 1);
    }

    /// Moves the focus by `delta` rows. Moving away cancels a confirmation.
    pub fn move_by(&mut self, delta: i32) {
        let last = self.len() as i32 - 1;
        let focus = (self.list.focus as i32 + delta).clamp(0, last) as usize;
        if focus != self.list.focus {
            self.confirming = None;
        }
        self.list.focus = focus;
    }

    /// Puts the focus on `row`, as the pointer does.
    pub fn focus_on(&mut self, row: usize) {
        self.move_by(row as i32 - self.list.focus as i32);
    }

    /// The changes Apply would make: ticked items that are on are turned
    /// off, and unticked items that Tiddy turned off are put back.
    pub fn changes(&self) -> Vec<Request> {
        self.rows
            .iter()
            .filter_map(|row| {
                if row.ticked && row.on {
                    Some(Request::Apply(row.id.clone()))
                } else if !row.ticked && !row.on && row.by_tiddy {
                    Some(Request::Revert(row.id.clone()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Whether Tiddy has anything of its own to undo.
    pub fn anything_to_undo(&self) -> bool {
        self.rows.iter().any(|row| row.by_tiddy)
    }

    /// Whether any of `requests` has to go through the admin helper.
    pub fn needs_admin(&self, requests: &[Request]) -> bool {
        requests.iter().any(|request| match request {
            Request::Apply(id) | Request::Revert(id) => {
                self.rows.iter().any(|row| row.id == *id && row.needs_admin)
            }
            Request::RestoreAll => self.rows.iter().any(|row| row.by_tiddy && row.needs_admin),
            Request::Report => false,
        })
    }

    /// Accept was pressed. On an item it changes the tick. On Apply or
    /// undo it asks for a second press, and on that second press returns
    /// the requests to carry out. On taking the baseline it returns the
    /// present background count at once. `Err` is a message for the owner.
    pub fn accept(&mut self) -> Result<Accepted, String> {
        if self.busy {
            return Err("Still working on the last change".to_owned());
        }
        match self.entry(self.list.focus) {
            Some(Entry::Item(index)) => {
                self.confirming = None;
                let row = &mut self.rows[index];
                if !row.can_change() {
                    return Err(row.fixed_reason().to_owned());
                }
                row.ticked = !row.ticked;
                Ok(Accepted::Nothing)
            }
            Some(Entry::Action(action)) => {
                let (requests, nothing_to_do) = match action {
                    OptimizeAction::Apply => (
                        self.changes(),
                        "Nothing to change: the PC matches the ticks",
                    ),
                    OptimizeAction::UndoAll => (
                        if self.anything_to_undo() {
                            vec![Request::RestoreAll]
                        } else {
                            Vec::new()
                        },
                        "Tiddy has not turned anything off",
                    ),
                    // Nothing on the PC changes, so there is no second press.
                    OptimizeAction::TakeBaseline => {
                        return match self.processes {
                            Some(now) => Ok(Accepted::TakeBaseline(now.background)),
                            None => Err("The processes have not been counted yet".to_owned()),
                        };
                    }
                };
                if requests.is_empty() {
                    self.confirming = None;
                    return Err(nothing_to_do.to_owned());
                }
                if self.confirming != Some(action) {
                    self.confirming = Some(action);
                    return Ok(Accepted::Nothing);
                }
                self.confirming = None;
                Ok(Accepted::Run(requests))
            }
            None => Ok(Accepted::Nothing),
        }
    }

    /// Back was pressed. Returns true if it cancelled a confirmation, in
    /// which case the tab stays open.
    pub fn back(&mut self) -> bool {
        self.confirming.take().is_some()
    }

    /// The words on an action row.
    pub fn action_text(&self, action: OptimizeAction) -> String {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        match action {
            OptimizeAction::Apply => {
                let changes = self.changes();
                let off = changes
                    .iter()
                    .filter(|request| matches!(request, Request::Apply(_)))
                    .count();
                let back = changes.len() - off;
                if self.confirming == Some(action) {
                    let admin = if self.needs_admin(&changes) || !self.helper_ready {
                        if self.helper_ready {
                            " (uses the admin helper)"
                        } else {
                            " (Windows will ask for admin rights once)"
                        }
                    } else {
                        ""
                    };
                    return format!(
                        "Press again to make {} change{}{admin}",
                        changes.len(),
                        plural(changes.len())
                    );
                }
                match (off, back) {
                    (0, 0) => "Apply: nothing to change".to_owned(),
                    (off, 0) => format!("Apply: turn off {off} item{}", plural(off)),
                    (0, back) => format!("Apply: turn {back} item{} back on", plural(back)),
                    (off, back) => format!("Apply: turn off {off}, turn {back} back on"),
                }
            }
            OptimizeAction::UndoAll => {
                let count = self.rows.iter().filter(|row| row.by_tiddy).count();
                if self.confirming == Some(action) {
                    format!("Press again to put {count} item{} back", plural(count))
                } else if count == 0 {
                    "Undo everything: Tiddy has turned nothing off".to_owned()
                } else {
                    format!("Undo everything Tiddy turned off ({count})")
                }
            }
            OptimizeAction::TakeBaseline => match self.processes {
                Some(now) => format!("Take the baseline now ({} background)", now.background),
                None => "Take the baseline now (still counting)".to_owned(),
            },
        }
    }

    /// The line at the top of the tab: background processes against the
    /// baseline, the total, and how much is off.
    pub fn summary(&self, baseline: &Baseline) -> String {
        let present = self.rows.iter().filter(|row| row.present).count();
        let off = self
            .rows
            .iter()
            .filter(|row| row.present && !row.on)
            .count();
        let by_tiddy = self.rows.iter().filter(|row| row.by_tiddy).count();
        // Only the background count is compared with the baseline. The
        // total swings with what is open and is shown for information.
        let processes = match self.processes {
            Some(now) => format!(
                "{} background  ·  baseline {}  ·  {} in all",
                now.background,
                baseline.figure(),
                now.total
            ),
            None => format!("baseline {} background", baseline.figure()),
        };
        format!("{processes}  ·  {off} of {present} off  ·  {by_tiddy} by Tiddy")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, on: bool, by_tiddy: bool, ticked: bool) -> OptimizeRow {
        OptimizeRow {
            id: id.to_owned(),
            name: id.to_owned(),
            what: String::new(),
            if_off: String::new(),
            saves: String::new(),
            state_text: String::new(),
            present: true,
            on,
            by_tiddy,
            needs_admin: id.starts_with("service"),
            deep: false,
            ticked,
        }
    }

    fn state() -> OptimizeState {
        OptimizeState {
            rows: vec![
                row("startup.on-ticked", true, false, true),
                row("startup.on-unticked", true, false, false),
                row("startup.already-off", false, false, true),
                row("service.off-by-tiddy", false, true, true),
            ],
            helper_ready: true,
            ..OptimizeState::default()
        }
    }

    #[test]
    fn rows_from_a_scan_start_ticked_when_off_or_recommended() {
        use crate::trimmer::catalog::Catalog;
        use crate::trimmer::value::Value;
        let catalog = Catalog::shipped();
        let item = |id: &str| catalog.get(id).unwrap();
        let on = State::On(Value::Startup { flag: None });
        let off = State::Off(Value::Task { enabled: false });
        let scan = |id: &str, state: &State, by_tiddy: bool| {
            OptimizeRow::from_scan(&Row {
                item: item(id),
                state: state.clone(),
                by_tiddy,
            })
        };
        // Recommended and on: ticked, so Apply would turn it off.
        assert!(scan("service.lghub-updater", &on, false).ticked);
        // Not recommended and on: left for the owner to tick.
        let lghub = scan("startup.lghub", &on, false);
        assert!(!lghub.ticked && lghub.can_change() && !lghub.needs_admin);
        // Off already: ticked, and not Tiddy's to change.
        let discord = scan("startup.discord", &off, false);
        assert!(discord.ticked && !discord.can_change());
        // Off by Tiddy: ticked, and can be unticked to put it back.
        assert!(scan("startup.lghub", &off, true).can_change());
        // A Deep item that is on is never ticked for the owner, and says
        // which tier it is.
        let spooler = scan("service.print-spooler", &on, false);
        assert!(spooler.deep && !spooler.ticked && spooler.can_change());
        assert_eq!(spooler.state_text, "Deep  ·  On");
        // Not on this PC: never ticked.
        let absent = scan("startup.steam", &State::Absent, false);
        assert!(!absent.ticked && !absent.can_change());
    }

    #[test]
    fn apply_turns_off_ticked_items_and_puts_back_unticked_ones_of_tiddys() {
        let mut state = state();
        assert_eq!(
            state.changes(),
            [Request::Apply("startup.on-ticked".into())]
        );
        state.rows[3].ticked = false;
        assert_eq!(
            state.changes(),
            [
                Request::Apply("startup.on-ticked".into()),
                Request::Revert("service.off-by-tiddy".into())
            ]
        );
        assert_eq!(
            state.action_text(OptimizeAction::Apply),
            "Apply: turn off 1, turn 1 back on"
        );
    }

    #[test]
    fn accept_on_an_item_only_changes_its_tick() {
        let mut state = state();
        state.list.focus = 1;
        assert_eq!(state.accept(), Ok(Accepted::Nothing));
        assert!(state.rows[1].ticked);
        assert_eq!(state.accept(), Ok(Accepted::Nothing));
        assert!(!state.rows[1].ticked);
    }

    #[test]
    fn an_item_that_was_already_off_keeps_its_tick() {
        let mut state = state();
        state.list.focus = 2;
        assert!(state.accept().is_err());
        assert!(state.rows[2].ticked);
        state.rows[2].present = false;
        assert_eq!(state.accept(), Err("Not on this PC".to_owned()));
    }

    #[test]
    fn apply_needs_a_second_press() {
        let mut state = state();
        state.list.focus = 4;
        assert_eq!(state.entry(4), Some(Entry::Action(OptimizeAction::Apply)));
        assert_eq!(state.accept(), Ok(Accepted::Nothing));
        assert_eq!(state.confirming, Some(OptimizeAction::Apply));
        assert_eq!(
            state.action_text(OptimizeAction::Apply),
            "Press again to make 1 change"
        );
        assert_eq!(
            state.accept(),
            Ok(Accepted::Run(vec![Request::Apply(
                "startup.on-ticked".into()
            )]))
        );
        assert_eq!(state.confirming, None);
    }

    #[test]
    fn moving_away_or_back_cancels_a_confirmation() {
        let mut state = state();
        state.list.focus = 4;
        state.accept().unwrap();
        state.move_by(-1);
        assert_eq!(state.confirming, None);
        state.move_by(1);
        state.accept().unwrap();
        assert!(state.back());
        assert!(!state.back());
        // The next press asks again instead of applying.
        assert_eq!(state.accept(), Ok(Accepted::Nothing));
    }

    #[test]
    fn apply_with_nothing_to_change_says_so() {
        let mut state = state();
        state.rows[0].ticked = false;
        state.list.focus = 4;
        assert!(state.accept().is_err());
        assert_eq!(state.confirming, None);
        assert_eq!(
            state.action_text(OptimizeAction::Apply),
            "Apply: nothing to change"
        );
    }

    #[test]
    fn undo_everything_needs_a_second_press_and_something_to_undo() {
        let mut state = state();
        state.list.focus = 5;
        assert_eq!(state.accept(), Ok(Accepted::Nothing));
        assert_eq!(state.accept(), Ok(Accepted::Run(vec![Request::RestoreAll])));
        state.rows[3].by_tiddy = false;
        assert!(state.accept().is_err());
    }

    #[test]
    fn the_confirmation_says_when_admin_rights_come_into_it() {
        let mut state = state();
        state.rows[3].ticked = false;
        state.list.focus = 4;
        state.accept().unwrap();
        assert_eq!(
            state.action_text(OptimizeAction::Apply),
            "Press again to make 2 changes (uses the admin helper)"
        );
        state.helper_ready = false;
        assert_eq!(
            state.action_text(OptimizeAction::Apply),
            "Press again to make 2 changes (Windows will ask for admin rights once)"
        );
    }

    #[test]
    fn nothing_is_accepted_while_a_change_is_under_way() {
        let mut state = state();
        state.busy = true;
        assert!(state.accept().is_err());
        assert!(state.rows[0].ticked);
    }

    #[test]
    fn a_fresh_scan_keeps_the_owners_ticks() {
        let mut state = state();
        state.rows[1].ticked = true;
        state.list.focus = 6;
        let mut fresh = state.rows.clone();
        fresh[1].ticked = false;
        fresh.pop();
        state.take_scan(fresh);
        assert!(state.rows[1].ticked);
        assert_eq!(state.list.focus, 5);
    }

    fn counted(state: &mut OptimizeState) {
        state.processes = Some(crate::trimmer::windows::ProcessCount {
            total: 252,
            system: 110,
            background: 134,
        });
    }

    #[test]
    fn the_summary_compares_background_processes_with_the_baseline() {
        let mut state = state();
        let estimated = Baseline::default();
        assert_eq!(
            state.summary(&estimated),
            "baseline about 138 background  ·  2 of 4 off  ·  1 by Tiddy"
        );
        counted(&mut state);
        assert_eq!(
            state.summary(&estimated),
            "134 background  ·  baseline about 138  ·  252 in all  ·  2 of 4 off  ·  1 by Tiddy"
        );
        // "about" is only there while the baseline is an estimate.
        let measured = Baseline {
            background: 130,
            taken: "2026-12-15".to_owned(),
            estimated: false,
        };
        assert_eq!(
            state.summary(&measured),
            "134 background  ·  baseline 130  ·  252 in all  ·  2 of 4 off  ·  1 by Tiddy"
        );
    }

    #[test]
    fn taking_the_baseline_is_the_last_row() {
        let mut state = state();
        assert_eq!(state.len(), 7);
        assert_eq!(state.entry(5), Some(Entry::Action(OptimizeAction::UndoAll)));
        assert_eq!(
            state.entry(6),
            Some(Entry::Action(OptimizeAction::TakeBaseline))
        );
        assert_eq!(
            state.action_text(OptimizeAction::TakeBaseline),
            "Take the baseline now (still counting)"
        );
        counted(&mut state);
        assert_eq!(
            state.action_text(OptimizeAction::TakeBaseline),
            "Take the baseline now (134 background)"
        );
    }

    #[test]
    fn taking_the_baseline_needs_one_press_and_touches_nothing_else() {
        let mut state = state();
        state.list.focus = 6;
        // Before the first count there is nothing to take.
        assert!(state.accept().is_err());
        counted(&mut state);
        let ticks: Vec<bool> = state.rows.iter().map(|row| row.ticked).collect();
        assert_eq!(state.accept(), Ok(Accepted::TakeBaseline(134)));
        assert_eq!(state.confirming, None);
        assert_eq!(
            state.rows.iter().map(|row| row.ticked).collect::<Vec<_>>(),
            ticks
        );
        // A second press takes it again rather than waiting for one.
        assert_eq!(state.accept(), Ok(Accepted::TakeBaseline(134)));
    }

    #[test]
    fn the_focus_stays_within_the_list() {
        let mut state = state();
        state.move_by(-3);
        assert_eq!(state.list.focus, 0);
        state.move_by(99);
        assert_eq!(state.list.focus, 6);
        assert_eq!(state.entry(7), None);
    }
}
