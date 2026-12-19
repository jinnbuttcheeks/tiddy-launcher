//! Sleep, restart, shut down and sign out.

/// Something the power screen can do to the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Restart,
    ShutDown,
    SignOut,
}

/// The Windows command that carries out `action`, as a program and its
/// arguments. Sleep has no command; it is a direct system call.
pub fn command_line(action: PowerAction) -> Option<(&'static str, &'static [&'static str])> {
    match action {
        PowerAction::Sleep => None,
        PowerAction::Restart => Some(("shutdown", &["/r", "/t", "0"])),
        PowerAction::ShutDown => Some(("shutdown", &["/s", "/t", "0"])),
        PowerAction::SignOut => Some(("shutdown", &["/l"])),
    }
}

/// Carries out `action`.
pub fn run(action: PowerAction) -> Result<(), String> {
    match command_line(action) {
        Some((program, arguments)) => std::process::Command::new(program)
            .args(arguments)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Windows refused: {error}")),
        None => {
            use windows::Win32::System::Power::SetSuspendState;
            // SAFETY: SetSuspendState takes three flags and no pointers.
            // (false, false, false): sleep rather than hibernate, let apps
            // object, keep wake events enabled.
            let slept = unsafe { SetSuspendState(0, 0, 0) } != 0;
            if slept {
                Ok(())
            } else {
                Err("Windows could not put the PC to sleep".to_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_are_exactly_the_windows_shutdown_commands() {
        assert_eq!(
            command_line(PowerAction::Restart),
            Some(("shutdown", &["/r", "/t", "0"][..]))
        );
        assert_eq!(
            command_line(PowerAction::ShutDown),
            Some(("shutdown", &["/s", "/t", "0"][..]))
        );
        assert_eq!(
            command_line(PowerAction::SignOut),
            Some(("shutdown", &["/l"][..]))
        );
    }

    #[test]
    fn sleep_has_no_command_line() {
        assert_eq!(command_line(PowerAction::Sleep), None);
    }
}
