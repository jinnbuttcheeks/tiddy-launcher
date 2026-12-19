//! Whether the panel is closed, opening, open or closing.

/// Where the panel is in its open and close cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Only the pill is showing and the window is pill-sized.
    Closed,
    /// The window is panel-sized and the panel is growing.
    Opening,
    Open,
    /// The panel is shrinking back; the window is still panel-sized.
    Closing,
}

/// The open and close state of the pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shell {
    phase: Phase,
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl Shell {
    pub fn new() -> Self {
        Self {
            phase: Phase::Closed,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Starts opening. Reverses a close that is under way.
    pub fn open(&mut self) {
        if matches!(self.phase, Phase::Closed | Phase::Closing) {
            self.phase = Phase::Opening;
        }
    }

    /// Starts closing. Reverses an open that is under way.
    pub fn close(&mut self) {
        if matches!(self.phase, Phase::Open | Phase::Opening) {
            self.phase = Phase::Closing;
        }
    }

    /// Opens if closed or closing, closes if open or opening.
    pub fn toggle(&mut self) {
        if self.wants_open() {
            self.close();
        } else {
            self.open();
        }
    }

    /// Call once a frame with whether the open and close animation has come
    /// to rest. Finishes an opening or a closing.
    pub fn tick(&mut self, settled: bool) {
        if !settled {
            return;
        }
        self.phase = match self.phase {
            Phase::Opening => Phase::Open,
            Phase::Closing => Phase::Closed,
            other => other,
        };
    }

    /// True while the panel is open or on its way open.
    pub fn wants_open(&self) -> bool {
        matches!(self.phase, Phase::Open | Phase::Opening)
    }

    /// True whenever the window must be panel-sized: every phase but Closed.
    pub fn window_open(&self) -> bool {
        self.phase != Phase::Closed
    }

    /// Where the open and close animation is heading: 1 for open, 0 for closed.
    pub fn target(&self) -> f32 {
        if self.wants_open() { 1.0 } else { 0.0 }
    }

    /// True while the panel should respond to keys, buttons and clicks.
    pub fn accepts_input(&self) -> bool {
        self.wants_open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_closed() {
        let shell = Shell::new();
        assert_eq!(shell.phase(), Phase::Closed);
        assert!(!shell.window_open());
        assert_eq!(shell.target(), 0.0);
        assert!(!shell.accepts_input());
    }

    #[test]
    fn a_full_open_and_close_cycle() {
        let mut shell = Shell::new();
        shell.toggle();
        assert_eq!(shell.phase(), Phase::Opening);
        assert!(shell.window_open());
        assert_eq!(shell.target(), 1.0);
        assert!(shell.accepts_input());

        shell.tick(true);
        assert_eq!(shell.phase(), Phase::Open);

        shell.toggle();
        assert_eq!(shell.phase(), Phase::Closing);
        // The window stays panel-sized until the panel has shrunk away.
        assert!(shell.window_open());
        assert_eq!(shell.target(), 0.0);
        assert!(!shell.accepts_input());

        shell.tick(true);
        assert_eq!(shell.phase(), Phase::Closed);
        assert!(!shell.window_open());
    }

    #[test]
    fn an_unsettled_animation_changes_nothing() {
        let mut shell = Shell::new();
        shell.open();
        shell.tick(false);
        assert_eq!(shell.phase(), Phase::Opening);
        shell.tick(true);
        shell.close();
        shell.tick(false);
        assert_eq!(shell.phase(), Phase::Closing);
    }

    #[test]
    fn open_reverses_a_close_under_way_and_close_reverses_an_open() {
        let mut shell = Shell::new();
        shell.open();
        shell.tick(true);
        shell.close();
        shell.open();
        assert_eq!(shell.phase(), Phase::Opening);
        shell.close();
        assert_eq!(shell.phase(), Phase::Closing);
    }

    #[test]
    fn repeated_requests_are_harmless() {
        let mut shell = Shell::new();
        shell.close();
        assert_eq!(shell.phase(), Phase::Closed);
        shell.open();
        shell.open();
        assert_eq!(shell.phase(), Phase::Opening);
        shell.tick(true);
        shell.open();
        assert_eq!(shell.phase(), Phase::Open);
        // Settling while resting changes nothing.
        shell.tick(true);
        assert_eq!(shell.phase(), Phase::Open);
    }
}
