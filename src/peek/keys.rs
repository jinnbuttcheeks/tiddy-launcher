//! Tiddy Peek's three shortcuts: which chords they may be set to, and what
//! stands in the way of registering one.

use crate::hotkeys;

/// What a Peek shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Shows or hides Quick Peek under the island.
    Quick,
    /// Pins the reference over the game, or takes the pin away.
    Pin,
    /// Moves the reference in front to interact with it, and back.
    Interact,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::Quick, Action::Pin, Action::Interact];

    /// The name the Settings screen gives the shortcut.
    pub fn title(self) -> &'static str {
        match self {
            Action::Quick => "   Quick Peek key",
            Action::Pin => "   Pin key",
            Action::Interact => "   Interact key",
        }
    }

    /// The identifier each shortcut is registered with Windows under.
    pub fn id(self) -> i32 {
        match self {
            Action::Quick => 0x5101,
            Action::Pin => 0x5102,
            Action::Interact => 0x5103,
        }
    }

    pub fn from_id(id: i32) -> Option<Action> {
        Action::ALL.into_iter().find(|action| action.id() == id)
    }

    /// The chords offered for this shortcut, in the order Settings steps
    /// through them; after the last comes Off. The lists do not overlap, so
    /// stepping one shortcut can never land on another's default. Alt with
    /// a letter sits beside WASD, so each list also offers chords that games
    /// seldom use.
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Action::Quick => &["Alt+Q", "Ctrl+Alt+Q", "Ctrl+Shift+F1", "Alt+F1"],
            Action::Pin => &["Alt+Shift+Q", "Ctrl+Alt+Shift+Q", "Ctrl+Shift+F2", "Alt+F2"],
            Action::Interact => &["Alt+W", "Ctrl+Alt+W", "Ctrl+Shift+F3", "Alt+F3"],
        }
    }
}

/// The chord after `current` among `action`'s choices, then Off (an empty
/// string), then the first choice again. A chord that is not among the
/// choices, such as one written into the settings file by hand, is
/// followed by the first.
pub fn next_choice(action: Action, current: &str) -> String {
    let choices = action.choices();
    if current.trim().is_empty() {
        return choices[0].to_owned();
    }
    let canonical = hotkeys::canonical(current);
    match choices
        .iter()
        .position(|choice| Some(*choice) == canonical.as_deref())
    {
        Some(at) if at + 1 < choices.len() => choices[at + 1].to_owned(),
        Some(_) => String::new(),
        None => choices[0].to_owned(),
    }
}

/// Why a shortcut is not working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The text is not a chord Tiddy understands.
    NotUnderstood,
    /// Another of Peek's shortcuts already has the same chord.
    SameAs(Action),
    /// One of Tiddy's own hotkeys (home or exit) has the same chord.
    TiddyUses(&'static str),
    /// Windows refused it: another program has registered the chord.
    Taken,
}

/// The shortcuts that cannot be registered as the settings stand, before
/// asking Windows: chords that are not understood, and chords that clash
/// with an earlier Peek shortcut or with Tiddy's own hotkeys. `wanted`
/// gives each action's chord (empty for off); `tiddy` gives Tiddy's own
/// hotkeys by name. Shortcuts that are off are never reported.
pub fn conflicts(
    wanted: &[(Action, &str)],
    tiddy: &[(&'static str, &str)],
) -> Vec<(Action, Problem)> {
    let mut found = Vec::new();
    let mut seen: Vec<(Action, (u32, u32))> = Vec::new();
    for (action, text) in wanted {
        if text.trim().is_empty() {
            continue;
        }
        let Some(chord) = hotkeys::parse(text) else {
            found.push((*action, Problem::NotUnderstood));
            continue;
        };
        if let Some((name, _)) = tiddy
            .iter()
            .find(|(_, own)| hotkeys::parse(own) == Some(chord))
        {
            found.push((*action, Problem::TiddyUses(name)));
            continue;
        }
        if let Some((earlier, _)) = seen.iter().find(|(_, other)| *other == chord) {
            found.push((*action, Problem::SameAs(*earlier)));
            continue;
        }
        seen.push((*action, chord));
    }
    found
}

/// What the Settings screen shows for a shortcut: its chord, or Off, and
/// what is wrong with it.
pub fn describe(chord: &str, problem: Option<&Problem>) -> String {
    if chord.trim().is_empty() {
        return "Off".to_owned();
    }
    let shown = hotkeys::canonical(chord).unwrap_or_else(|| chord.trim().to_owned());
    match problem {
        None => shown,
        Some(Problem::NotUnderstood) => format!("{shown} · not understood"),
        Some(Problem::SameAs(other)) => {
            format!("{shown} · same as {}", other.title().trim().to_lowercase())
        }
        Some(Problem::TiddyUses(name)) => format!("{shown} · Tiddy's {name} key"),
        Some(Problem::Taken) => format!("{shown} · used by another program"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_first_choices_and_every_choice_is_a_valid_chord() {
        let defaults = crate::settings::Settings::default();
        assert_eq!(Action::Quick.choices()[0], defaults.peek_quick_hotkey);
        assert_eq!(Action::Pin.choices()[0], defaults.peek_pin_hotkey);
        assert_eq!(Action::Interact.choices()[0], defaults.peek_interact_hotkey);
        for action in Action::ALL {
            for choice in action.choices() {
                assert_eq!(hotkeys::canonical(choice).as_deref(), Some(*choice));
            }
        }
    }

    #[test]
    fn the_choices_of_different_shortcuts_never_overlap() {
        for a in Action::ALL {
            for b in Action::ALL.into_iter().filter(|b| *b != a) {
                for choice in a.choices() {
                    assert!(!b.choices().contains(choice));
                }
            }
        }
    }

    #[test]
    fn stepping_goes_through_the_choices_then_off_then_round() {
        let mut at = "Alt+Q".to_owned();
        let mut seen = vec![at.clone()];
        for _ in 0..5 {
            at = next_choice(Action::Quick, &at);
            seen.push(at.clone());
        }
        assert_eq!(
            seen,
            [
                "Alt+Q",
                "Ctrl+Alt+Q",
                "Ctrl+Shift+F1",
                "Alt+F1",
                "",
                "Alt+Q"
            ]
        );
        // Written by hand in another spelling, it is still recognised.
        assert_eq!(next_choice(Action::Quick, "alt + q"), "Ctrl+Alt+Q");
        // Something else entirely starts the list again.
        assert_eq!(next_choice(Action::Pin, "Ctrl+Alt+F9"), "Alt+Shift+Q");
    }

    #[test]
    fn ids_go_both_ways_and_do_not_meet_tiddys_own() {
        for action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
            assert!(action.id() > 2);
        }
        assert_eq!(Action::from_id(1), None);
    }

    #[test]
    fn clashes_with_each_other_and_with_tiddys_hotkeys_are_reported() {
        let tiddy = [("home", "Ctrl+Alt+Home"), ("exit", "Ctrl+Alt+Shift+End")];
        let fine = conflicts(
            &[
                (Action::Quick, "Alt+Q"),
                (Action::Pin, "Alt+Shift+Q"),
                (Action::Interact, "Alt+W"),
            ],
            &tiddy,
        );
        assert!(fine.is_empty());
        let found = conflicts(
            &[
                (Action::Quick, "Alt+Q"),
                (Action::Pin, "alt+q"),
                (Action::Interact, "ctrl+alt+home"),
            ],
            &tiddy,
        );
        assert_eq!(
            found,
            [
                (Action::Pin, Problem::SameAs(Action::Quick)),
                (Action::Interact, Problem::TiddyUses("home")),
            ]
        );
        let odd = conflicts(
            &[
                (Action::Quick, "Q"),
                (Action::Pin, ""),
                (Action::Interact, " "),
            ],
            &tiddy,
        );
        assert_eq!(odd, [(Action::Quick, Problem::NotUnderstood)]);
    }

    #[test]
    fn settings_say_the_chord_and_what_is_wrong() {
        assert_eq!(describe("", None), "Off");
        assert_eq!(describe("alt+q", None), "Alt+Q");
        assert_eq!(
            describe("Alt+Q", Some(&Problem::Taken)),
            "Alt+Q · used by another program"
        );
        assert_eq!(
            describe("Alt+Q", Some(&Problem::SameAs(Action::Quick))),
            "Alt+Q · same as quick peek key"
        );
        assert_eq!(
            describe("Ctrl+Alt+Home", Some(&Problem::TiddyUses("home"))),
            "Ctrl+Alt+Home · Tiddy's home key"
        );
        assert_eq!(
            describe("Q", Some(&Problem::NotUnderstood)),
            "Q · not understood"
        );
    }
}
