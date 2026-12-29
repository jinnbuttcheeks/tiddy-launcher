//! The arithmetic of the router. Nothing here allocates after it is made.

/// Samples a second, in every source and in the mix.
pub const RATE: u32 = 48_000;
/// One moment of sound, left and right.
pub type Frame = [f32; 2];

/// How many frames a source should have waiting when the mix asks for more.
const TARGET: f32 = 1_200.0;
/// How long nothing new may come, in frames that were asked for, before the
/// little that waits in a source at rest counts as over: 50 ms.
const STALE: usize = 2_400;
/// The most a source is sped up or slowed down to follow the output's
/// clock. Clocks differ by far less, and this is too little to be heard.
const MOST_STRETCH: f64 = 0.004;

/// A source's sound on its way into the mix. It is read slightly faster or
/// slower than it was made, so that two clocks that disagree neither run it
/// dry nor let the delay grow.
pub struct Ring {
    frames: Box<[Frame]>,
    /// Frames ever written, and the next to be read.
    written: u64,
    read: u64,
    /// Where between two frames the reading is.
    part: f64,
    /// How many have been waiting lately.
    usual: f32,
    running: bool,
    /// How much was asked for since something last came, while at rest, and
    /// how much had come by then.
    idle: usize,
    seen: u64,
    /// How often it ran dry while running, and how often old sound was
    /// thrown away.
    pub dry: u32,
    pub skipped: u32,
}

impl Ring {
    pub fn new() -> Self {
        Self {
            frames: vec![[0.0; 2]; 16_384].into_boxed_slice(),
            written: 0,
            read: 0,
            part: 0.0,
            usual: TARGET,
            running: false,
            idle: 0,
            seen: 0,
            dry: 0,
            skipped: 0,
        }
    }

    pub fn waiting(&self) -> usize {
        (self.written - self.read) as usize
    }

    fn at(&self, index: u64) -> Frame {
        self.frames[index as usize % self.frames.len()]
    }

    pub fn push(&mut self, frame: Frame) {
        let len = self.frames.len();
        self.frames[self.written as usize % len] = frame;
        self.written += 1;
        if self.waiting() > len - 8 {
            self.read = self.written - TARGET as u64;
            self.skipped += 1;
        }
    }

    /// Called once before each block is read: decides how fast to read it.
    fn step(&mut self) -> f64 {
        let waiting = self.waiting() as f32;
        // After a stall the sound comes all at once. Being late for good
        // would be worse than one gap.
        if waiting > TARGET * 4.0 {
            self.read = self.written - TARGET as u64;
            self.usual = TARGET;
            self.skipped += 1;
        }
        self.usual += (self.waiting() as f32 - self.usual) * 0.05;
        let off = f64::from((self.usual - TARGET) / TARGET);
        1.0 + (off * 0.01).clamp(-MOST_STRETCH, MOST_STRETCH)
    }

    /// Lets go of a sound too short to be begun with once its source has
    /// fallen silent. It would otherwise be heard in front of the next one,
    /// however much later that comes.
    fn forget_old(&mut self, asked: usize) {
        if self.written != self.seen {
            self.seen = self.written;
            self.idle = 0;
        }
        self.idle += asked;
        if self.idle >= STALE {
            self.idle = 0;
            self.read = self.written;
            self.part = 0.0;
        }
    }

    /// Calls `put` with the next `count` frames, or with silence for those
    /// that are not there.
    pub fn read(&mut self, count: usize, mut put: impl FnMut(usize, Frame)) {
        if !self.running {
            if self.waiting() < TARGET as usize {
                self.forget_old(count);
                return (0..count).for_each(|index| put(index, [0.0; 2]));
            }
            self.running = true;
            self.usual = TARGET;
        }
        let step = self.step();
        for index in 0..count {
            // The curve needs the three frames that follow.
            if !self.running || self.waiting() < 4 {
                if self.running {
                    self.running = false;
                    self.dry += 1;
                }
                put(index, [0.0; 2]);
                continue;
            }
            let near = [0, 1, 2, 3].map(|ahead| self.at(self.read + ahead));
            let part = self.part as f32;
            put(
                index,
                std::array::from_fn(|side| curve(near.map(|frame| frame[side]), part)),
            );
            self.part += step;
            let whole = self.part as u64;
            self.read += whole;
            self.part -= whole as f64;
        }
    }
}

/// The value `part` of the way from the second to the third of four samples
/// in a row, on a smooth curve through them.
fn curve([a, b, c, d]: [f32; 4], part: f32) -> f32 {
    let one = (c - a) * 0.5;
    let two = a - 2.5 * b + 2.0 * c - 0.5 * d;
    let three = (d - a) * 0.5 + (b - c) * 1.5;
    ((three * part + two) * part + one) * part + b
}

/// A volume that glides to where it is set, since a jump is heard as a
/// click.
#[derive(Default)]
pub struct Glide(f32);

impl Glide {
    /// The volume for the next frame: nearly there after 10 ms.
    pub fn next(&mut self, to: f32) -> f32 {
        self.0 += (to - self.0) * 0.008;
        if (self.0 - to).abs() < 1e-5 {
            self.0 = to;
        }
        self.0
    }

    pub fn is_silent(&self) -> bool {
        self.0 == 0.0
    }
}

/// Keeps the mix from going past full scale, without adding delay: it turns
/// down at once and comes back over about 80 ms.
pub struct Limiter(f32);

impl Limiter {
    pub const CEILING: f32 = 0.94;

    pub fn new() -> Self {
        Self(1.0)
    }

    pub fn next(&mut self, [left, right]: Frame) -> Frame {
        // Sound that is no number must not reach anyone's ears. Each side
        // is asked, since the larger of two passes over what is no number.
        if !left.is_finite() || !right.is_finite() {
            return [0.0; 2];
        }
        let peak = left.abs().max(right.abs());
        self.0 += (1.0 - self.0) * 0.000_26;
        if peak * self.0 > Self::CEILING {
            self.0 = Self::CEILING / peak;
        }
        [left * self.0, right * self.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(index: u64) -> f32 {
        (index as f64 * 440.0 * std::f64::consts::TAU / f64::from(RATE)).sin() as f32 * 0.5
    }

    /// Runs a source whose clock is off by `off` for `seconds`, and returns
    /// the ring and the largest step between two frames that came out.
    fn run(off: f64, seconds: usize) -> (Ring, f32) {
        let mut ring = Ring::new();
        let (mut made, mut due) = (0, 0.0);
        let (mut last, mut jump) = (None::<f32>, 0.0_f32);
        for block in 0..seconds * 100 {
            due += 480.0 * (1.0 + off);
            while (made as f64) < due {
                ring.push([tone(made); 2]);
                made += 1;
            }
            ring.read(480, |_, [left, _]| {
                if block > 20 {
                    jump = jump.max((left - last.unwrap_or(left)).abs());
                }
                last = Some(left);
            });
        }
        (ring, jump)
    }

    #[test]
    fn clocks_that_disagree_neither_run_dry_nor_fall_behind() {
        for off in [-0.001, -0.0001, 0.0, 0.0001, 0.001] {
            // Two minutes: at worst 5,760 frames apart.
            let (ring, jump) = run(off, 120);
            assert_eq!((ring.dry, ring.skipped), (0, 0), "{off}");
            assert!(ring.waiting() < 1_900, "{off}: {} waiting", ring.waiting());
            // A 440 Hz tone at half scale moves by at most 0.029 a frame.
            assert!(jump < 0.03, "{off}: jumped by {jump}");
        }
    }

    #[test]
    fn a_stall_does_not_leave_a_lasting_delay() {
        let mut ring = Ring::new();
        (0..10_000).for_each(|index| ring.push([tone(index); 2]));
        ring.read(480, |_, _| {});
        assert!(ring.waiting() <= TARGET as usize);
        assert_eq!(ring.skipped, 1);
    }

    #[test]
    fn a_source_that_ends_gives_silence_and_starts_again_whole() {
        let mut ring = Ring::new();
        (0..1_200).for_each(|_| ring.push([0.5; 2]));
        ring.read(960, |_, _| {});
        let mut last = [1.0; 2];
        ring.read(480, |_, frame| last = frame);
        assert_eq!((last, ring.dry), ([0.0; 2], 1));
        (0..800).for_each(|_| ring.push([0.5; 2]));
        ring.read(100, |_, frame| assert_eq!(frame, [0.0; 2]));
        (0..400).for_each(|_| ring.push([0.5; 2]));
        ring.read(100, |_, frame| last = frame);
        assert_eq!(last, [0.5; 2]);
    }

    #[test]
    fn a_short_sound_is_not_kept_for_the_next_one() {
        let mut ring = Ring::new();
        (0..600).for_each(|_| ring.push([0.5; 2]));
        (0..10).for_each(|_| ring.read(480, |_, frame| assert_eq!(frame, [0.0; 2])));
        (0..1_200).for_each(|_| ring.push([0.25; 2]));
        let mut first = None;
        ring.read(480, |_, frame| first = first.or(Some(frame)));
        assert_eq!(first, Some([0.25; 2]));
    }

    #[test]
    fn a_sound_that_comes_slowly_is_waited_for() {
        let mut ring = Ring::new();
        let mut heard = false;
        for _ in 0..10 {
            (0..240).for_each(|_| ring.push([0.5; 2]));
            ring.read(240, |_, frame| heard |= frame == [0.5; 2]);
        }
        assert!(heard);
    }

    #[test]
    fn a_volume_glides_and_arrives() {
        let mut glide = Glide::default();
        assert!(glide.next(1.0) < 0.01);
        (0..2_000).for_each(|_| {
            glide.next(1.0);
        });
        assert_eq!(glide.next(1.0), 1.0);
        (0..2_000).for_each(|_| {
            glide.next(0.0);
        });
        assert!(glide.is_silent());
    }

    #[test]
    fn the_mix_never_goes_past_the_ceiling() {
        let mut limiter = Limiter::new();
        for index in 0..96_000 {
            let [left, right] = limiter.next([tone(index) * 8.0, tone(index) * -3.0]);
            assert!(left.abs() <= Limiter::CEILING + 1e-6 && right.abs() <= Limiter::CEILING);
        }
        for bad in [[f32::NAN, 0.0], [0.0, f32::NAN], [f32::INFINITY, 0.0]] {
            assert_eq!(limiter.next(bad), [0.0; 2]);
        }
        (0..96_000).for_each(|_| {
            limiter.next([0.1; 2]);
        });
        assert!(limiter.next([0.1; 2])[0] > 0.099);
    }
}
