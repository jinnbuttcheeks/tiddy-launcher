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

/// Whether the sound of `program`, a file name in lower case, may be sent.
pub fn may_send(program: &str) -> bool {
    !program.is_empty() && program != "tiddy.exe" && !is_chat(program) && !SHELLS.contains(&program)
}

/// Whether people talk to each other in `program`.
pub fn is_chat(program: &str) -> bool {
    VOICE_CHAT.contains(&program)
}

/// How much to raise an app's captured sound so that its volume in Windows
/// makes no difference to others. `None` when it is silent there: Windows
/// then hands over silence, which nothing can be made of.
pub fn make_up(local: Level) -> Option<f32> {
    (!local.muted && local.percent > 0).then(|| 100.0 / f32::from(local.percent.min(100)))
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
}
