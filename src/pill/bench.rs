//! The test hook's `bench` command: the running program opens and closes
//! its own panel, or switches tabs, or types, many times over, and times
//! itself from inside. Only a copy started with `--control` can run it.
//!
//! What is timed ends when the interface thread starts the frame after the
//! one that drew the result, by which time that frame has been handed to
//! Windows. The display adds its own delay after that, which a program
//! cannot see.

use std::time::{Duration, Instant};

use eframe::egui;

use super::PillApp;
use super::state::Phase;
use crate::perf::Samples;
use crate::ui::screens::Screen;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Tabs,
    Type,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Ready to do the thing again.
    Ready,
    /// Asked for; the frame that shows it has not been drawn.
    Asked,
    /// Drawn; the next frame's start says it has been handed over.
    Drawn,
    /// Waiting for the library read that opening may have started.
    Settling,
    /// Closing the panel again.
    Closing,
}

/// A run under way.
pub(super) struct Bench {
    kind: Kind,
    left: usize,
    stage: Stage,
    since: Instant,
    step: usize,
    /// From asking to the end of the interface code that drew the result.
    drawn: Samples,
    /// From asking to the start of the frame after.
    handed_over: Samples,
    /// From opening until the library's contents were settled.
    settled: Samples,
    closed: Samples,
    /// The search itself.
    search: Samples,
    /// The interface code of every frame, and eframe's own figure for the
    /// whole frame's processor time.
    frame: Samples,
    whole_frame: Samples,
}

const TABS: [Screen; 3] = [Screen::Library, Screen::Apps, Screen::Home];
const WORDS: [&str; 6] = ["s", "st", "ste", "game 1", "call", "zzz"];

impl Bench {
    /// Reads `open 200`, `tabs 300` or `type 600`.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let (kind, times) = text.split_once(' ')?;
        Some(Self {
            kind: match kind {
                "open" => Kind::Open,
                "tabs" => Kind::Tabs,
                "type" => Kind::Type,
                _ => return None,
            },
            left: times.trim().parse().ok()?,
            stage: Stage::Ready,
            since: Instant::now(),
            step: 0,
            drawn: Samples::default(),
            handed_over: Samples::default(),
            settled: Samples::default(),
            closed: Samples::default(),
            search: Samples::default(),
            frame: Samples::default(),
            whole_frame: Samples::default(),
        })
    }

    fn report(&self) -> String {
        [
            ("drawn", &self.drawn),
            ("handed over", &self.handed_over),
            ("library settled", &self.settled),
            ("closed", &self.closed),
            ("search", &self.search),
            ("interface code per frame", &self.frame),
            ("whole frame, processor", &self.whole_frame),
        ]
        .into_iter()
        .filter(|(_, samples)| !samples.is_empty())
        .map(|(name, samples)| samples.line(&format!("{:?} {name}", self.kind)) + "\n")
        .collect()
    }
}

impl PillApp {
    /// Moves a run on by one frame, which began at `began`. Called at the
    /// end of the frame.
    pub(super) fn step_bench(&mut self, ctx: &egui::Context, began: Instant, whole: Option<f32>) {
        let Some(mut bench) = self.bench.take() else {
            return;
        };
        bench.frame.add(began.elapsed());
        if let Some(whole) = whole {
            bench.whole_frame.add(Duration::from_secs_f32(whole));
        }
        ctx.request_repaint();
        // Something outside the run (a click elsewhere, the pointer passing
        // over) may close the panel; the run then starts that step again.
        if bench.since.elapsed() > Duration::from_secs(20) {
            bench.stage = Stage::Ready;
        }
        match bench.stage {
            Stage::Ready if bench.left == 0 => {
                if let Some(dir) = &self.launch.control {
                    let _ = std::fs::write(dir.join("bench.txt"), bench.report());
                }
                return;
            }
            Stage::Ready => {
                bench.since = Instant::now();
                match bench.kind {
                    Kind::Open => self.open_with(ctx, false),
                    Kind::Tabs => self.go(TABS[bench.step % TABS.len()], ctx),
                    Kind::Type => {
                        self.browse.screen = Screen::Home;
                        self.query = WORDS[bench.step % WORDS.len()].to_owned();
                        let started = Instant::now();
                        self.update_results();
                        bench.search.add(started.elapsed());
                    }
                }
                bench.step += 1;
                bench.stage = Stage::Asked;
            }
            Stage::Asked if self.shell.phase() == Phase::Open => {
                bench.drawn.add(bench.since.elapsed());
                bench.stage = Stage::Drawn;
            }
            Stage::Asked => {}
            Stage::Drawn => {
                bench.handed_over.add(began.duration_since(bench.since));
                bench.stage = if bench.kind == Kind::Open {
                    Stage::Settling
                } else {
                    bench.left -= 1;
                    Stage::Ready
                };
            }
            Stage::Settling if self.loading.is_none() && self.admin_marks_news.is_none() => {
                bench.settled.add(bench.since.elapsed());
                bench.since = Instant::now();
                self.close(false);
                bench.stage = Stage::Closing;
            }
            Stage::Settling => {}
            Stage::Closing if self.shell.phase() == Phase::Closed => {
                bench.closed.add(bench.since.elapsed());
                bench.left -= 1;
                bench.stage = Stage::Ready;
            }
            Stage::Closing => {}
        }
        self.bench = Some(bench);
    }
}
