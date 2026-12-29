//! What others hear: mixes a microphone and chosen apps into a virtual
//! cable, whose other end other programs use as their microphone.
//!
//! Nothing here runs until [`engine::Router::start`] is called, and routes
//! are never saved, so Tiddy always starts with nothing being sent.

pub mod cable;
pub mod dsp;
pub mod engine;
pub mod open;
pub mod service;

use crate::sound::Level;
use open::Process;

const TIDDY: &str = "tiddy.exe";

/// Programs people talk in. Sending what they play back into them would
/// have others hear themselves.
const VOICE_CHAT: [&str; 12] = [
    "discord.exe",
    "discordptb.exe",
    "discordcanary.exe",
    "vesktop.exe",
    "teamspeak.exe",
    "ts3client_win64.exe",
    "mumble.exe",
    "skype.exe",
    "ms-teams.exe",
    "teams.exe",
    "zoom.exe",
    "slack.exe",
];

/// What starts nearly everything else: an app's sound is taken together
/// with that of all it started, so these would send the whole desktop, or
/// with Steam every game and its own voice chat.
const SHELLS: [&str; 5] = [
    "explorer.exe",
    "rustyfiles.exe",
    "svchost.exe",
    "steam.exe",
    "steamwebhelper.exe",
];

/// A voice chat starts one of these when a link in it is clicked, and plays
/// nothing through it. Those it does play through have other names, such as
/// `msedgewebview2.exe`.
const BROWSERS: [&str; 8] = [
    "brave.exe",
    "chrome.exe",
    "firefox.exe",
    "msedge.exe",
    "opera.exe",
    "vivaldi.exe",
    "waterfox.exe",
    "zen.exe",
];

/// Whether the sound of `program`, a file name in lower case, may be sent.
pub fn may_send(program: &str) -> bool {
    !program.is_empty() && program != TIDDY && !is_chat(program) && !SHELLS.contains(&program)
}

/// Whether people talk to each other in `program`.
pub fn is_chat(program: &str) -> bool {
    VOICE_CHAT.contains(&program)
}

/// Why the sound of `process`, which is taken together with that of all it
/// started, may not be sent, in words that follow its name. `own` is the
/// number of this Tiddy's process.
pub fn objection(all: &[Process], process: u32, own: u32) -> Option<&'static str> {
    let family = open::family(all, process);
    if family.iter().any(|one| is_chat(&one.program)) {
        return Some("started a voice chat");
    }
    // A voice chat may play its calls through a program it started.
    let browser = all
        .iter()
        .any(|one| one.id == process && BROWSERS.contains(&one.program.as_str()));
    if !browser
        && open::ancestors(all, process)
            .iter()
            .any(|one| is_chat(&one.program))
    {
        return Some("was started by a voice chat");
    }
    // The mix itself would be among what is taken.
    if family
        .iter()
        .any(|one| one.id == own || one.program == TIDDY)
    {
        return Some("started Tiddy");
    }
    // One that started nothing is only a folder's window on its way.
    let started_some = |id: u32| all.iter().any(|one| one.parent == id && one.id != id);
    family
        .iter()
        .any(|one| SHELLS.contains(&one.program.as_str()) && started_some(one.id))
        .then_some("started the desktop or Steam")
}

/// The processes to take the sound of `program` from, when `sounding` are
/// those of that name that have sound open. An error says, in words that
/// follow its name, why it is not sent.
pub fn sources(
    all: &[Process],
    program: &str,
    sounding: &[u32],
    own: u32,
) -> Result<Vec<u32>, String> {
    // The names of what runs are in lower case in every alphabet.
    let roots = open::roots(all, &program.to_lowercase(), sounding);
    if roots.is_empty() {
        return Err("has no sound open any more".to_owned());
    }
    // They share one row, so one that may not be sent keeps all from it.
    match roots.iter().find_map(|root| objection(all, *root, own)) {
        Some(why) => Err(format!("{why}, so its sound cannot be sent")),
        None => Ok(roots),
    }
}

/// The most an app's sound is raised. It bounds how loud others hear the
/// moment in which an app that was turned down here is turned up again.
pub const MOST_MAKE_UP: f32 = 8.0;

/// How much to raise an app's captured sound so that its volume in Windows
/// makes no difference to others, unless it is lower than [`MOST_MAKE_UP`]
/// can make up for. `None` when it is silent there: Windows
/// then hands over silence, which nothing can be made of.
pub fn make_up(local: Level) -> Option<f32> {
    (!local.muted && local.percent > 0)
        .then(|| (100.0 / f32::from(local.percent.min(100))).min(MOST_MAKE_UP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_chat_and_tiddy_are_never_sent() {
        assert!(may_send("spotifast.exe"));
        for program in ["discord.exe", "tiddy.exe", "explorer.exe", "steam.exe", ""] {
            assert!(!may_send(program), "{program}");
        }
    }

    #[test]
    fn the_volume_heard_here_does_not_change_what_is_sent() {
        let at = |percent, muted| make_up(Level { percent, muted });
        assert_eq!(at(100, false), Some(1.0));
        assert_eq!(at(20, false), Some(5.0));
        assert_eq!(at(0, false), None);
        assert_eq!(at(50, true), None);
    }

    #[test]
    fn a_very_quiet_app_is_raised_only_so_far() {
        for percent in 1..=100 {
            let raise = make_up(Level {
                percent,
                muted: false,
            });
            assert!(raise.unwrap() <= MOST_MAKE_UP, "{percent}");
        }
    }

    fn running(all: &[(u32, u32, &str)]) -> Vec<Process> {
        all.iter()
            .map(|(id, parent, program)| Process {
                id: *id,
                parent: *parent,
                program: (*program).to_owned(),
                born: 0,
            })
            .collect()
    }

    const OWN: u32 = 99;

    #[test]
    fn only_the_programs_that_have_sound_open_are_taken() {
        let all = running(&[
            (1, 0, "explorer.exe"),
            (10, 1, "javaw.exe"),
            (20, 1, "javaw.exe"),
            (21, 20, "javaw.exe"),
        ]);
        let from = |sounding: &[u32]| sources(&all, "javaw.exe", sounding, OWN);
        assert_eq!(from(&[21]), Ok(vec![20]));
        assert_eq!(from(&[21, 10, 20]), Ok(vec![20, 10]));
        assert!(from(&[]).is_err());
        assert!(from(&[1]).is_err());
    }

    #[test]
    fn what_a_voice_chat_started_is_never_sent() {
        let all = running(&[
            (1, 0, "explorer.exe"),
            (2, 1, "ms-teams.exe"),
            (3, 2, "helper.exe"),
            (4, 3, "msedgewebview2.exe"),
            (5, 1, "app.exe"),
            (6, 5, "msedgewebview2.exe"),
        ]);
        let from = |sounding: &[u32]| sources(&all, "msedgewebview2.exe", sounding, OWN);
        assert!(from(&[4]).unwrap_err().contains("by a voice chat"));
        // Which of the two is meant cannot be told.
        assert!(from(&[6, 4]).is_err());
        assert_eq!(from(&[6]), Ok(vec![6]));
        assert!(sources(&all, "explorer.exe", &[1], OWN).is_err());
    }

    #[test]
    fn a_browser_that_a_link_in_a_voice_chat_opened_may_be_sent() {
        let all = running(&[
            (1, 0, "discord.exe"),
            (2, 1, "brave.exe"),
            (3, 2, "brave.exe"),
            (4, 1, "helper.exe"),
        ]);
        assert_eq!(sources(&all, "brave.exe", &[3], OWN), Ok(vec![2]));
        assert!(sources(&all, "helper.exe", &[4], OWN).is_err());
    }

    #[test]
    fn what_started_tiddy_is_never_sent() {
        let all = running(&[
            (1, 0, "terminal.exe"),
            (2, 1, "shell.exe"),
            (OWN, 2, "renamed.exe"),
            (3, OWN, "game.exe"),
            (4, 0, "ide.exe"),
            (5, 4, "tiddy.exe"),
        ]);
        assert!(objection(&all, 1, OWN).unwrap().contains("Tiddy"));
        assert!(objection(&all, 4, OWN).unwrap().contains("Tiddy"));
        // What Tiddy started itself does not hold Tiddy's own sound.
        assert_eq!(objection(&all, 3, OWN), None);
    }

    #[test]
    fn what_started_the_desktop_is_never_sent() {
        let mut all = running(&[(1, 0, "tool.exe"), (2, 1, "explorer.exe")]);
        // A folder's window that is about to hand over to the real one.
        assert_eq!(objection(&all, 1, OWN), None);
        all.extend(running(&[(3, 2, "game.exe")]));
        assert!(objection(&all, 1, OWN).is_some());
    }
}
