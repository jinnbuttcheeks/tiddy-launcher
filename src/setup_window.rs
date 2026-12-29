//! The window that installs Tiddy, the one for other makers' programs that
//! go with it, and the one that removes Tiddy: three pages of an ordinary
//! window, in a process of its own. The work is done on a thread, so the
//! window keeps answering, and nothing starts before a button is pressed.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::extras::{self, Extra, Way};
use crate::installer::{self, Choices, Removal};
use crate::ui::fonts;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self as w, Weight};
use crate::update::Version;

/// The flag that opens the window on the extras alone.
pub const EXTRAS_FLAG: &str = "--extras";

const SIZE: Vec2 = Vec2::new(720.0, 680.0);
/// The outer margin.
const EDGE: f32 = 36.0;
const THEME: Theme = Theme::DARK;
/// Something that did not work out.
const WRONG: Color32 = Color32::from_rgb(240, 138, 128);

/// What the window is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Install,
    Extras,
    Remove,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Install => "Tiddy Setup",
            Page::Extras => "Tiddy Extras",
            Page::Remove => "Remove Tiddy",
        }
    }
}

/// Opens the window on `page` and returns once it is closed.
pub fn run(page: Page, args: &[String]) -> eframe::Result {
    // Looked at before a copy is put aside, which would find it open too
    // and be left behind.
    let ended = is_open_elsewhere() || (page == Page::Remove && installer::move_aside());
    if ended || is_open_already() {
        if page == Page::Remove {
            installer::clean_up_aside();
        }
        return Ok(());
    }
    let test = args
        .iter()
        .position(|arg| arg == "--control")
        .and_then(|at| args.get(at + 1))
        .map(PathBuf::from);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(page.title())
        .with_inner_size(SIZE)
        .with_resizable(false)
        .with_maximize_button(false);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/tiddy.png")) {
        viewport = viewport.with_icon(icon);
    }
    if test.is_some() {
        viewport = viewport.with_active(false);
        if let Some(second) = crate::monitors::second() {
            let corner = Pos2::new(second.left as f32, second.top as f32) / second.scale;
            viewport = viewport.with_position(corner + Vec2::new(120.0, 80.0));
        }
    }
    let mut options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        centered: test.is_none(),
        ..Default::default()
    };
    {
        use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
        let mut create = WgpuSetupCreateNew::without_display_handle();
        create.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
        create.device_descriptor = std::sync::Arc::new(|_| crate::gpu::device_descriptor());
        options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(create);
    }
    let done = eframe::run_native(
        page.title(),
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts::definitions());
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(SetupWindow::new(page, test)))
        }),
    );
    if page == Page::Remove {
        installer::clean_up_aside();
    }
    done
}

/// Whether another of these windows is open, without counting as one.
fn is_open_elsewhere() -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    use windows::core::w;
    // SAFETY: the name is a static null-terminated string, and the handle is
    // closed again at once.
    match unsafe {
        OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            w!("Local\\TiddySetupWindow"),
        )
    } {
        Ok(mutex) => {
            // SAFETY: as above.
            let _ = unsafe { CloseHandle(mutex) };
            true
        }
        Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// Whether another of these windows is open. Two would get in each other's
/// way.
fn is_open_already() -> bool {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;
    // SAFETY: the name is a static null-terminated string. The handle is
    // kept open for the life of the process on purpose.
    unsafe {
        let _mutex = CreateMutexW(None, false, w!("Local\\TiddySetupWindow"));
        matches!(GetLastError(), ERROR_ALREADY_EXISTS | ERROR_ACCESS_DENIED)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Waiting,
    Running,
    Done,
    Failed(String),
}

/// One line of the list of what is being done.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    title: String,
    state: State,
}

enum News {
    Step(usize, State),
    Note(String),
    Finished,
    Folder(PathBuf),
}

struct SetupWindow {
    page: Page,
    /// Filled once the button has been pressed.
    steps: Vec<Step>,
    notes: Vec<String>,
    working: bool,
    news: (Sender<News>, Receiver<News>),

    choices: Choices,
    /// Why the chosen folder will not do.
    folder_problem: Option<String>,
    choosing: bool,
    /// The version that is installed now; empty if it is not known.
    installed: Option<String>,
    there: [bool; extras::ALL.len()],
    ticked: [bool; extras::ALL.len()],
    has_winget: bool,
    elevated: bool,
    /// The installed Tiddy is meant to start with administrator rights.
    runs_as_admin: bool,
    changes: usize,
    removal: Removal,

    test: Option<TestHook>,
}

/// Lets a test press the window's buttons and look at it.
struct TestHook {
    folder: PathBuf,
    events: Vec<egui::Event>,
}

impl SetupWindow {
    fn new(page: Page, test: Option<PathBuf>) -> Self {
        let installed = installer::installed();
        let folder = installed
            .as_ref()
            .map(|entry| entry.folder.clone())
            .or_else(crate::autostart::default_folder)
            .unwrap_or_default();
        let (start_menu, desktop) = installer::links();
        // Before there was an entry in Windows' list, there was no shortcut
        // in the Start menu to leave out either.
        let known = installed
            .as_ref()
            .is_some_and(|entry| !entry.version.is_empty());
        let changes = if page == Page::Remove {
            installer::changes_in_force()
        } else {
            0
        };
        Self {
            page,
            steps: Vec::new(),
            notes: Vec::new(),
            working: false,
            news: channel(),
            folder_problem: (page == Page::Install)
                .then(|| installer::check_folder(&folder).err())
                .flatten(),
            choices: Choices {
                folder,
                sign_in: installed.is_none() || crate::autostart::method().is_some(),
                start_menu: start_menu || !known,
                desktop,
            },
            choosing: false,
            installed: installed.map(|entry| entry.version),
            there: extras::installed(),
            ticked: [false; extras::ALL.len()],
            has_winget: extras::winget().is_some(),
            elevated: crate::trimmer::windows::is_elevated(),
            runs_as_admin: crate::autostart::wants_admin(),
            changes,
            removal: Removal {
                undo_changes: changes > 0,
                delete_settings: false,
            },
            test: test.map(|folder| TestHook {
                folder,
                events: Vec::new(),
            }),
        }
    }

    /// The extras to install, by their place in the list.
    fn chosen(&self) -> Vec<usize> {
        (0..extras::ALL.len())
            .filter(|&at| self.ticked[at] && !self.there[at])
            .collect()
    }

    fn finished(&self) -> bool {
        !self.steps.is_empty() && !self.working
    }

    fn failed(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step.state, State::Failed(_)))
    }

    /// Starts doing what the page is for, on a thread.
    fn begin(&mut self, ctx: &egui::Context) {
        type Work = Box<dyn FnOnce() -> Result<Vec<String>, String> + Send>;
        let mut work: Vec<(String, Work)> = Vec::new();
        match self.page {
            Page::Install => {
                let choices = self.choices.clone();
                work.push((
                    "Tiddy".to_owned(),
                    Box::new(move || installer::install(&choices).map(|done| done.notes)),
                ));
            }
            Page::Remove => {
                let removal = self.removal;
                work.push((
                    "Removing Tiddy".to_owned(),
                    Box::new(move || installer::remove(removal).map(|()| Vec::new())),
                ));
            }
            Page::Extras => {}
        }
        if self.page != Page::Remove {
            for at in self.chosen() {
                let extra: &'static Extra = &extras::ALL[at];
                work.push((
                    extra.name.to_owned(),
                    Box::new(move || extras::install(extra).map(|()| Vec::new())),
                ));
            }
        }
        if work.is_empty() {
            return;
        }
        self.notes.clear();
        self.steps = work
            .iter()
            .map(|(title, _)| Step {
                title: title.clone(),
                state: State::Waiting,
            })
            .collect();
        self.working = true;
        // Without Tiddy itself the extras are of no use.
        let first_matters = self.page == Page::Install;
        let (tell, wake) = (self.news.0.clone(), ctx.clone());
        crate::quiet::spawn("tiddy-setup", move || {
            let say = |news: News| {
                let _ = tell.send(news);
                wake.request_repaint();
            };
            for (at, (_, job)) in work.into_iter().enumerate() {
                say(News::Step(at, State::Running));
                match job() {
                    Ok(notes) => {
                        notes.into_iter().for_each(|note| say(News::Note(note)));
                        say(News::Step(at, State::Done));
                    }
                    Err(error) => {
                        say(News::Step(at, State::Failed(error)));
                        if at == 0 && first_matters {
                            break;
                        }
                    }
                }
            }
            say(News::Finished);
        });
    }

    /// Asks for a folder with Windows' own window, on a thread.
    fn choose_folder(&mut self, ctx: &egui::Context) {
        self.choosing = true;
        let start = self
            .choices
            .folder
            .ancestors()
            .find(|part| part.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let (tell, wake) = (self.news.0.clone(), ctx.clone());
        crate::quiet::spawn("tiddy-folder", move || {
            let picked = rfd::FileDialog::new()
                .set_title("Choose where Tiddy goes")
                .set_directory(start)
                .pick_folder();
            let _ = tell.send(News::Folder(
                picked
                    .map(|folder| installer::folder_in(&folder))
                    .unwrap_or_default(),
            ));
            wake.request_repaint();
        });
    }

    fn set_folder(&mut self, folder: PathBuf) {
        self.folder_problem = installer::check_folder(&folder).err();
        self.choices.folder = folder;
    }

    fn take_news(&mut self) {
        while let Ok(news) = self.news.1.try_recv() {
            match news {
                News::Step(at, state) => {
                    if let Some(step) = self.steps.get_mut(at) {
                        step.state = state;
                    }
                }
                News::Note(note) => self.notes.push(note),
                News::Finished => {
                    self.working = false;
                    self.there = extras::installed();
                    self.ticked = [false; extras::ALL.len()];
                }
                News::Folder(folder) => {
                    self.choosing = false;
                    if !folder.as_os_str().is_empty() {
                        self.set_folder(folder);
                    }
                }
            }
        }
    }

    // ----- drawing ------------------------------------------------------------

    fn heading(&self, ui: &Ui, area: Rect, title: &str, below: &str) {
        let painter = ui.painter();
        let left = area.left() + EDGE;
        w::text(
            painter,
            Pos2::new(left, area.top() + 28.0),
            Align2::LEFT_TOP,
            title,
            w::font(30.0, Weight::Bold),
            THEME.ink,
        );
        w::text(
            painter,
            Pos2::new(left, area.top() + 70.0),
            Align2::LEFT_TOP,
            below,
            w::font(14.0, Weight::Regular),
            THEME.mid,
        );
    }

    fn permission_note(&self) -> &'static str {
        if self.runs_as_admin {
            "Tiddy runs as administrator here, so Windows will ask you once."
        } else {
            "Only for your account, so Windows needs no permission."
        }
    }

    fn install_page(&mut self, ui: &mut Ui, area: Rect) {
        let new = Version::running();
        let below = match self.installed.as_deref().map(Version::parse) {
            None => "A launcher that lives at the top of your screen.".to_owned(),
            Some(Some(old)) if old == new => {
                format!("Tiddy {new} is installed. This installs it again.")
            }
            Some(Some(old)) if old > new => {
                format!("Tiddy {old} is installed. This goes back to the older {new}.")
            }
            Some(Some(old)) => format!("Updates Tiddy {old} to {new}. Your settings stay."),
            Some(None) => format!("Updates Tiddy to {new}. Your settings stay."),
        };
        let title = format!("Install Tiddy {new}");
        self.heading(ui, area, &title, &below);

        // Where it goes.
        let (left, right) = (area.left() + EDGE, area.right() - EDGE);
        let mut top = area.top() + 112.0;
        let field = Rect::from_min_max(Pos2::new(left, top), Pos2::new(right - 116.0, top + 40.0));
        ui.painter().rect_filled(field, 8.0, THEME.selected);
        w::text_elided(
            ui.painter(),
            Pos2::new(field.left() + 14.0, field.center().y),
            field.width() - 28.0,
            &self.choices.folder.display().to_string(),
            w::font(14.0, Weight::Regular),
            THEME.ink,
        );
        let change =
            Rect::from_min_max(Pos2::new(right - 104.0, top), Pos2::new(right, top + 40.0));
        if button(ui, change, "Change", false, !self.choosing) {
            self.choose_folder(ui.ctx());
        }
        top += 48.0;
        let (note, colour) = match &self.folder_problem {
            Some(problem) => (problem.as_str(), WRONG),
            None => (self.permission_note(), THEME.mid),
        };
        w::text(
            ui.painter(),
            Pos2::new(left, top),
            Align2::LEFT_TOP,
            note,
            w::font(13.0, Weight::Regular),
            colour,
        );

        top += 34.0;
        let third = (right - left) / 3.0;
        for (at, (title, on)) in [
            ("Start when I sign in", &mut self.choices.sign_in),
            ("Start menu shortcut", &mut self.choices.start_menu),
            ("Desktop shortcut", &mut self.choices.desktop),
        ]
        .into_iter()
        .enumerate()
        {
            let row = Rect::from_min_size(
                Pos2::new(left + third * at as f32, top),
                Vec2::new(third - 8.0, 32.0),
            );
            tick(ui, row, title, on, true);
        }

        top += 56.0;
        w::text(
            ui.painter(),
            Pos2::new(left, top),
            Align2::LEFT_TOP,
            "Extras",
            w::font(17.0, Weight::Semibold),
            THEME.ink,
        );
        w::text(
            ui.painter(),
            Pos2::new(left + 64.0, top + 3.0),
            Align2::LEFT_TOP,
            "Optional. Each one comes from its own maker, not from Tiddy.",
            w::font(13.0, Weight::Regular),
            THEME.mid,
        );
        self.extras_list(
            ui,
            Rect::from_min_max(Pos2::new(left, top + 32.0), area.max),
        );

        let name = if self.installed.is_some() {
            "Update"
        } else {
            "Install"
        };
        let ready = self.folder_problem.is_none() && !self.choosing;
        if self.foot(ui, area, name, ready) {
            self.begin(ui.ctx());
        }
    }

    fn extras_page(&mut self, ui: &mut Ui, area: Rect) {
        self.heading(
            ui,
            area,
            "Extras",
            "Programs that some of Tiddy's features work with. Each one comes from its own maker.",
        );
        let list = Rect::from_min_max(Pos2::new(area.left() + EDGE, area.top() + 116.0), area.max);
        self.extras_list(ui, list);
        let ready = !self.chosen().is_empty();
        if self.foot(ui, area, "Install", ready) {
            self.begin(ui.ctx());
        }
    }

    fn extras_list(&mut self, ui: &mut Ui, area: Rect) {
        let right = ui.max_rect().right() - EDGE;
        let mut top = area.top();
        for (at, extra) in extras::ALL.iter().enumerate() {
            let there = self.there[at];
            // Windows 11 comes with it, so it is only of note when missing.
            if there && extra.id == "webview2" {
                continue;
            }
            let row = Rect::from_min_max(Pos2::new(area.left(), top), Pos2::new(right, top + 44.0));
            top += 47.0;
            let text = Pos2::new(row.left() + 34.0, row.top());
            let can = matches!(extra.way, Way::Winget(_)) && self.has_winget && !self.elevated;
            match extra.way {
                _ if there => {
                    w::text(
                        ui.painter(),
                        row.right_center(),
                        Align2::RIGHT_CENTER,
                        "Installed",
                        w::font(13.0, Weight::Regular),
                        THEME.mid,
                    );
                    mark(ui, box_in(row), THEME.mid);
                }
                Way::Winget(_) => {
                    let hit = Rect::from_min_max(row.min, Pos2::new(right - 90.0, row.bottom()));
                    let response = ui.interact(hit, ui.scope_id().with(extra.id), sense(can));
                    if can && response.clicked() {
                        self.ticked[at] = !self.ticked[at];
                    }
                    check_box(ui, box_in(row), self.ticked[at], can, &response);
                }
                Way::Page(page) => {
                    let link = Rect::from_min_max(
                        Pos2::new(right - 96.0, row.top() + 6.0),
                        Pos2::new(right, row.bottom() - 6.0),
                    );
                    if button(ui, link, "Its page", false, true) {
                        let _ = crate::launch::open_as_user(page.as_ref());
                    }
                }
            }
            let ink = if there || can || matches!(extra.way, Way::Page(_)) {
                THEME.ink
            } else {
                THEME.low
            };
            let painter = ui.painter();
            w::text(
                painter,
                text + Vec2::new(0.0, 3.0),
                Align2::LEFT_TOP,
                extra.name,
                w::font(14.0, Weight::Semibold),
                ink,
            );
            w::text(
                painter,
                text + Vec2::new(0.0, 23.0),
                Align2::LEFT_TOP,
                extra.adds,
                w::font(12.5, Weight::Regular),
                THEME.mid,
            );
        }
    }

    fn remove_page(&mut self, ui: &mut Ui, area: Rect) {
        let below = if self.installed.is_some() {
            "Tiddy closes, and its programs and shortcuts go."
        } else {
            "Tiddy's programs are gone already. This clears up what is left."
        };
        self.heading(ui, area, "Remove Tiddy", below);
        let (left, right) = (area.left() + EDGE, area.right() - EDGE);
        let mut top = area.top() + 126.0;
        let row = |top: f32| Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, top + 32.0));
        let note = |ui: &Ui, top: f32, text: &str| {
            let galley = ui.painter().layout(
                text.to_owned(),
                w::font(13.0, Weight::Regular),
                THEME.mid,
                right - left - 34.0,
            );
            let height = galley.size().y;
            ui.painter()
                .galley(Pos2::new(left + 34.0, top), galley, THEME.mid);
            height
        };
        if self.changes > 0 {
            let title = match self.changes {
                1 => "Put back the change Optimize made to Windows".to_owned(),
                many => format!("Put back the {many} changes Optimize made to Windows"),
            };
            let was = self.removal.undo_changes;
            tick(ui, row(top), &title, &mut self.removal.undo_changes, true);
            if was && !self.removal.undo_changes {
                self.removal.delete_settings = false;
            }
            top += 32.0;
            top += note(
                ui,
                top,
                "Without this they stay in force. Tiddy has to be installed again to undo them.",
            ) + 18.0;
        }
        // The record of those changes is among the settings.
        let can = self.changes == 0 || self.removal.undo_changes;
        tick(
            ui,
            row(top),
            "Delete my settings too",
            &mut self.removal.delete_settings,
            can,
        );
        top += 32.0;
        top += note(
            ui,
            top,
            "Pins, covers, game notes and what Peek's pages keep. This cannot be undone.",
        ) + 30.0;
        w::text(
            ui.painter(),
            Pos2::new(left, top),
            Align2::LEFT_TOP,
            "Your games, your apps and the extras stay as they are.",
            w::font(14.0, Weight::Regular),
            THEME.ink,
        );
        if self.foot(ui, area, "Remove", true) {
            self.begin(ui.ctx());
        }
    }

    /// The line and the button at the bottom. True if it was pressed.
    fn foot(&self, ui: &mut Ui, area: Rect, name: &str, ready: bool) -> bool {
        let note = if self.page == Page::Remove {
            ""
        } else if self.elevated {
            "Extras are not installed with administrator rights. Look under Settings in Tiddy."
        } else if !self.has_winget {
            "Extras need winget, which comes with App Installer from the Microsoft Store."
        } else if self.chosen().is_empty() && self.page == Page::Extras {
            ""
        } else if self.chosen().is_empty() {
            "Extras can also be installed later, under Settings in Tiddy."
        } else {
            "winget downloads the extras you ticked. By going on you accept\ntheir makers' licence terms. Windows may ask for permission."
        };
        let bottom = area.bottom() - 28.0;
        let middle = bottom - 21.0;
        w::text(
            ui.painter(),
            Pos2::new(area.left() + EDGE, middle),
            Align2::LEFT_CENTER,
            note,
            w::font(12.5, Weight::Regular),
            THEME.mid,
        );
        let at = Rect::from_min_max(
            Pos2::new(area.right() - EDGE - 132.0, bottom - 42.0),
            Pos2::new(area.right() - EDGE, bottom),
        );
        button(ui, at, name, true, ready)
    }

    /// What is being done, or what came of it.
    fn progress_page(&mut self, ui: &mut Ui, area: Rect) {
        let main_failed = matches!(
            self.steps.first(),
            Some(Step {
                state: State::Failed(_),
                ..
            })
        );
        let (title, below) = match (self.page, self.working) {
            (Page::Remove, true) => ("Removing Tiddy", "This takes a moment."),
            (Page::Remove, false) if main_failed => ("Tiddy is still here", "See below for why."),
            (Page::Remove, false) => ("Tiddy is removed", "Thank you for trying it."),
            (_, true) => (
                "Installing",
                "Windows or another maker's installer may ask you something. Look for its window.",
            ),
            (Page::Install, false) if main_failed => {
                ("Tiddy was not installed", "See below for why.")
            }
            (Page::Install, false) => (
                "Tiddy is ready",
                "Rest the pointer on the bar at the top of your screen to open it.",
            ),
            (Page::Extras, false) if self.failed() => {
                ("Not everything was installed", "See below for why.")
            }
            (Page::Extras, false) => (
                "All installed",
                "Start Tiddy again if a feature does not see them yet.",
            ),
        };
        self.heading(ui, area, title, below);
        let (left, right) = (area.left() + EDGE, area.right() - EDGE);
        let mut top = area.top() + 122.0;
        let paragraph = |ui: &Ui, text: &str, indent: f32, size: f32, colour: Color32, top: f32| {
            let galley = ui.painter().layout(
                text.to_owned(),
                w::font(size, Weight::Regular),
                colour,
                right - left - indent,
            );
            let height = galley.size().y;
            ui.painter()
                .galley(Pos2::new(left + indent, top), galley, colour);
            height
        };
        for step in &self.steps {
            let spot =
                Rect::from_center_size(Pos2::new(left + 10.0, top + 11.0), Vec2::splat(20.0));
            let (word, colour) = match &step.state {
                State::Waiting => ("Waiting", THEME.low),
                State::Running => ("Working", THEME.mid),
                State::Done => ("Done", THEME.mid),
                State::Failed(_) => ("Did not work", WRONG),
            };
            match &step.state {
                State::Waiting => {
                    ui.painter().circle_filled(spot.center(), 3.0, THEME.low);
                }
                State::Running => {
                    egui::Spinner::new()
                        .size(18.0)
                        .color(THEME.ink)
                        .paint_at(ui, spot);
                }
                State::Done => mark(ui, spot, THEME.ink),
                State::Failed(_) => {
                    let line = Stroke::new(2.0, WRONG);
                    let (c, r) = (spot.center(), 5.0);
                    ui.painter()
                        .line_segment([c + Vec2::splat(-r), c + Vec2::splat(r)], line);
                    ui.painter()
                        .line_segment([c + Vec2::new(-r, r), c + Vec2::new(r, -r)], line);
                }
            }
            w::text(
                ui.painter(),
                Pos2::new(left + 34.0, top),
                Align2::LEFT_TOP,
                &step.title,
                w::font(16.0, Weight::Semibold),
                THEME.ink,
            );
            w::text(
                ui.painter(),
                Pos2::new(right, top + 2.0),
                Align2::RIGHT_TOP,
                word,
                w::font(13.0, Weight::Regular),
                colour,
            );
            top += 26.0;
            if let State::Failed(why) = &step.state {
                top += paragraph(ui, why, 34.0, 13.5, THEME.mid, top);
            }
            top += 16.0;
        }
        for note in &self.notes {
            top += paragraph(ui, note, 34.0, 13.5, WRONG, top) + 8.0;
        }
        if self.working {
            return;
        }
        let bottom = area.bottom() - 28.0;
        let spot = |from_right: f32| {
            Rect::from_min_size(
                Pos2::new(right - 132.0 - from_right, bottom - 42.0),
                Vec2::new(132.0, 42.0),
            )
        };
        if main_failed && self.page != Page::Extras {
            if button(ui, spot(0.0), "Back", true, true) {
                self.steps.clear();
                self.notes.clear();
                self.set_folder(self.choices.folder.clone());
                self.changes = if self.page == Page::Remove {
                    installer::changes_in_force()
                } else {
                    0
                };
            }
        } else if self.page == Page::Install {
            if button(ui, spot(0.0), "Open Tiddy", true, true) {
                match installer::start(true) {
                    Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(error) => self.notes.push(error),
                }
            }
            if button(ui, spot(144.0), "Close", false, true) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if button(ui, spot(0.0), "Close", true, true) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // ----- for tests -------------------------------------------------------------

    /// Carries out what a test wrote to `cmd.txt`, one command a line, and
    /// says how things stand in `state.txt`.
    fn follow_test(&mut self, ctx: &egui::Context) {
        let Some(hook) = &mut self.test else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let folder = hook.folder.clone();
        let file = folder.join("cmd.txt");
        let commands = std::fs::read_to_string(&file).unwrap_or_default();
        if !commands.is_empty() {
            let _ = std::fs::remove_file(file);
        }
        for command in commands.lines() {
            let (word, rest) = command
                .trim()
                .split_once(' ')
                .unwrap_or((command.trim(), ""));
            match word {
                "click" => {
                    let mut numbers = rest.split(' ').filter_map(|number| number.parse().ok());
                    let (Some(x), Some(y)) = (numbers.next(), numbers.next()) else {
                        continue;
                    };
                    let pos = Pos2::new(x, y);
                    hook.events.push(egui::Event::PointerMoved(pos));
                    for pressed in [true, false] {
                        hook.events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                }
                "folder" => {
                    let folder = installer::folder_in(Path::new(rest));
                    let _ = self.news.0.send(News::Folder(folder));
                }
                "snap" => {
                    let path = folder.join(rest);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::ScreenshotCallback::new(move |image| {
                            let bytes = image.pixels().iter().flat_map(|c| c.to_array()).collect();
                            let size = (image.width() as u32, image.height() as u32);
                            if let Some(image) = image::RgbaImage::from_raw(size.0, size.1, bytes) {
                                let _ = image.save(path);
                            }
                        }),
                    ));
                }
                "quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                _ => {}
            }
        }
        let state = format!(
            "page={:?}\nfolder={}\nproblem={:?}\nworking={}\nfinished={}\nsteps={:?}\nnotes={:?}\nthere={:?}\nticked={:?}\n",
            self.page,
            self.choices.folder.display(),
            self.folder_problem,
            self.working,
            self.finished(),
            self.steps,
            self.notes,
            self.there,
            self.ticked,
        );
        let _ = std::fs::write(folder.join("state.txt"), state);
    }
}

impl eframe::App for SetupWindow {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(hook) = &mut self.test
            && !hook.events.is_empty()
        {
            // The owner's own pointer must not get in between.
            raw.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::PointerMoved(_) | egui::Event::PointerGone
                )
            });
            raw.events.append(&mut hook.events);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.take_news();
        let ctx = ui.ctx().clone();
        self.follow_test(&ctx);
        let area = ctx.content_rect();
        ui.painter().rect_filled(area, 0.0, THEME.ground);
        // Half way through, the programs would be left half installed.
        if self.working && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if !self.steps.is_empty() {
            self.progress_page(ui, area);
        } else {
            match self.page {
                Page::Install => self.install_page(ui, area),
                Page::Extras => self.extras_page(ui, area),
                Page::Remove => self.remove_page(ui, area),
            }
        }
    }
}

// ----- the parts ----------------------------------------------------------------

fn sense(enabled: bool) -> Sense {
    if enabled {
        Sense::click()
    } else {
        Sense::hover()
    }
}

/// A ring round what the Tab key has reached.
fn focus_ring(ui: &Ui, rect: Rect, response: &egui::Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(10),
            Stroke::new(2.0, THEME.ink),
            egui::StrokeKind::Outside,
        );
    }
}

fn button(ui: &mut Ui, rect: Rect, name: &str, main: bool, enabled: bool) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(("button", name)), sense(enabled));
    let lit = enabled && response.hovered();
    let (fill, ink) = match (main, enabled) {
        (true, true) if lit => (Color32::WHITE, THEME.ground),
        (true, true) => (THEME.accent, THEME.ground),
        (false, true) if lit => (Color32::from_rgb(48, 48, 54), THEME.ink),
        (false, true) => (THEME.selected, THEME.ink),
        (_, false) => (THEME.raised, THEME.low),
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    w::text(
        ui.painter(),
        rect.center(),
        Align2::CENTER_CENTER,
        name,
        w::font(14.0, Weight::Semibold),
        ink,
    );
    focus_ring(ui, rect, &response);
    enabled && response.clicked()
}

/// Where a row's box goes: at its left end.
fn box_in(row: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(row.left() + 10.0, row.center().y),
        Vec2::splat(20.0),
    )
}

/// A tick, drawn in `rect`.
fn mark(ui: &Ui, rect: Rect, colour: Color32) {
    let at = |x: f32, y: f32| rect.min + Vec2::new(rect.width() * x, rect.height() * y);
    ui.painter().add(egui::Shape::line(
        vec![at(0.26, 0.53), at(0.43, 0.70), at(0.75, 0.33)],
        Stroke::new(2.0, colour),
    ));
}

fn check_box(ui: &Ui, rect: Rect, on: bool, enabled: bool, response: &egui::Response) {
    if on {
        let fill = if enabled { THEME.accent } else { THEME.low };
        ui.painter().rect_filled(rect, 5.0, fill);
        mark(ui, rect, THEME.ground);
    } else {
        let edge = match (enabled, response.hovered()) {
            (false, _) => THEME.line,
            (true, true) => THEME.ink,
            (true, false) => THEME.mid,
        };
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.5, edge),
            egui::StrokeKind::Inside,
        );
    }
    focus_ring(ui, rect, response);
}

/// A box with a title that can be ticked.
fn tick(ui: &mut Ui, row: Rect, title: &str, on: &mut bool, enabled: bool) {
    let response = ui.interact(row, ui.scope_id().with(("tick", title)), sense(enabled));
    if enabled && response.clicked() {
        *on = !*on;
    }
    check_box(ui, box_in(row), *on, enabled, &response);
    w::text(
        ui.painter(),
        Pos2::new(row.left() + 34.0, row.center().y),
        Align2::LEFT_CENTER,
        title,
        w::font(14.0, Weight::Semibold),
        if enabled { THEME.ink } else { THEME.low },
    );
}
