//! The web engine behind Peek's pages: Windows' own WebView2, set up so
//! that a page can only be read and used in place. Runs only in the browser
//! process (see [`super::host`]), never in Tiddy itself.
//!
//! A page may not download files, open other windows, start other programs
//! or be granted permissions such as the camera or notifications. Requests
//! to known advertising and tracking sites are refused.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use webview_windows::Win32::Foundation::{HWND, RECT};
use webview_windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, ContentLoadingEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, LaunchingExternalUriSchemeEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    ScriptDialogOpeningEventHandler, TrySuspendCompletedHandler, WebResourceRequestedEventHandler,
    take_pwstr,
};

use super::ads;

/// What the engine tells the browser process.
pub enum Event {
    /// The engine is ready to show pages.
    Ready(Web),
    /// The engine could not start, and why.
    Failed(String),
    /// The page asked for last has begun to show.
    Content,
    Title(String),
    /// The engine has stopped for good.
    Gone,
}

type Tell = Rc<dyn Fn(Event)>;
type Result<T> = webview_windows::core::Result<T>;

/// A running engine, attached to one window.
#[derive(Clone)]
pub struct Web {
    environment: ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    view: ICoreWebView2,
    /// The saved address the page started from.
    home: Rc<RefCell<String>>,
}

/// The installed engine's version, or `None` when Windows does not have it.
pub fn version() -> Option<String> {
    let mut found = PWSTR::null();
    // SAFETY: a local the call writes a string to, which `take_pwstr` frees.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut found) }.ok()?;
    let version = take_pwstr(found);
    (!version.is_empty()).then_some(version)
}

/// Whether a page may take the engine to `address`. Files are only opened
/// from a reference that is itself a file.
pub fn may_visit(address: &str, home: &str) -> bool {
    let scheme = |text: &str| {
        text.split_once(':')
            .map(|(scheme, _)| scheme.to_ascii_lowercase())
            .unwrap_or_default()
    };
    match scheme(address).as_str() {
        "https" | "http" => true,
        "file" => scheme(home) == "file",
        "about" => address.eq_ignore_ascii_case("about:blank"),
        _ => false,
    }
}

/// Starts the engine for `window`, keeping its data in `folder`. The answer
/// comes later, as [`Event::Ready`] or [`Event::Failed`].
pub fn start(window: isize, folder: &Path, tell: Tell) {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: plain setters on an object not shared yet.
    unsafe {
        // A pinned page waits outside every display while its picture shows
        // over the game; without this the engine would stop drawing it.
        options.set_additional_browser_arguments(
            "--disable-features=CalculateNativeWinOcclusion".to_owned(),
        );
        // Crash reports stay on this PC.
        options.set_is_custom_crash_reporting_enabled(true);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let told = Rc::clone(&tell);
    let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            match (result, environment) {
                (Ok(()), Some(environment)) => attach(window, environment, told),
                (Err(error), _) => told(Event::Failed(error.message())),
                _ => told(Event::Failed("no engine was made".to_owned())),
            }
            Ok(())
        },
    ));
    // SAFETY: every argument outlives the call; the handler is called on
    // this thread from its message loop.
    let asked = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(folder.as_os_str()),
            &options,
            &made,
        )
    };
    if let Err(error) = asked {
        tell(Event::Failed(error.message()));
    }
}

fn attach(window: isize, environment: ICoreWebView2Environment, tell: Tell) {
    let told = Rc::clone(&tell);
    let owner = environment.clone();
    let made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |result, controller| {
            let made = result.and_then(|()| {
                let controller = controller.ok_or_else(webview_windows::core::Error::empty)?;
                Web::set_up(environment, controller, &told)
            });
            told(match made {
                Ok(web) => Event::Ready(web),
                Err(error) => Event::Failed(error.message()),
            });
            Ok(())
        },
    ));
    // SAFETY: the window belongs to this thread and lives as long as the
    // process; the handler is called on this thread.
    let asked = unsafe { owner.CreateCoreWebView2Controller(HWND(window as *mut _), &made) };
    if let Err(error) = asked {
        tell(Event::Failed(error.message()));
    }
}

/// Reads a string an engine call hands out.
fn text(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut found = PWSTR::null();
    match read(&mut found) {
        Ok(()) => take_pwstr(found),
        Err(_) => String::new(),
    }
}

impl Web {
    fn set_up(
        environment: ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
        tell: &Tell,
    ) -> Result<Web> {
        // SAFETY: calls on this thread's own engine objects. Every handler
        // runs on this thread and keeps only counted references.
        unsafe {
            let view = controller.CoreWebView2()?;
            let web = Web {
                environment,
                controller,
                view,
                home: Rc::default(),
            };
            let settings = web.view.Settings()?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
                settings.SetIsPasswordAutosaveEnabled(false)?;
                settings.SetIsGeneralAutofillEnabled(false)?;
            }
            web.keep_in_place()?;
            web.refuse_ads()?;
            web.report(tell)?;
            Ok(web)
        }
    }

    /// Keeps pages inside Peek: no other windows, programs, downloads,
    /// permissions or dialogs.
    unsafe fn keep_in_place(&self) -> Result<()> {
        let mut token = 0_i64;
        // SAFETY: as in `set_up`.
        unsafe {
            let home = Rc::clone(&self.home);
            self.view.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args
                        && !may_visit(&text(|out| args.Uri(out)), &home.borrow())
                    {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // A link that would open a window opens in the page's place.
            // Windows a page opens by itself are dropped.
            let home = Rc::clone(&self.home);
            self.view.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |view, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    let mut clicked = BOOL::default();
                    args.IsUserInitiated(&mut clicked)?;
                    let address = text(|out| args.Uri(out));
                    if clicked.as_bool()
                        && may_visit(&address, &home.borrow())
                        && let Some(view) = view
                    {
                        view.Navigate(&HSTRING::from(address))?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.view.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    args.map_or(Ok(()), |args| {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)
                    })
                })),
                &mut token,
            )?;
            // Leaving a page is never held up by a question from it.
            self.view.add_ScriptDialogOpening(
                &ScriptDialogOpeningEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                        args.Kind(&mut kind)?;
                        if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
                            args.Accept()?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // Without these two the engine is too old to be kept in place,
            // so it is not used.
            self.view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                        args.SetHandled(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.view
                .cast::<ICoreWebView2_18>()?
                .add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        args.map_or(Ok(()), |args| args.SetCancel(true))
                    })),
                    &mut token,
                )
        }
    }

    /// Refuses requests to the sites in [`ads::SITES`]. The engine only asks
    /// about those, so other requests are not slowed down.
    unsafe fn refuse_ads(&self) -> Result<()> {
        let mut token = 0_i64;
        // SAFETY: as in `set_up`.
        unsafe {
            let view = self.view.cast::<ICoreWebView2_22>()?;
            for filter in ads::filters() {
                view.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &HSTRING::from(filter),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?;
            }
            let environment = self.environment.clone();
            self.view.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |view, args| {
                    let (Some(view), Some(args)) = (view, args) else {
                        return Ok(());
                    };
                    let request = args.Request()?;
                    let wanted = text(|out| request.Uri(out));
                    let page = text(|out| view.Source(out));
                    if ads::refused(&wanted, &page) {
                        let answer = environment.CreateWebResourceResponse(
                            None,
                            403,
                            &HSTRING::from("Blocked"),
                            &HSTRING::new(),
                        )?;
                        args.SetResponse(&answer)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(ads::HIDE_EMPTY_PLACES),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| {
                    Ok(())
                })),
            )
        }
    }

    unsafe fn report(&self, tell: &Tell) -> Result<()> {
        let mut token = 0_i64;
        // SAFETY: as in `set_up`.
        unsafe {
            let told = Rc::clone(tell);
            self.view.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                    told(Event::Content);
                    Ok(())
                })),
                &mut token,
            )?;
            let told = Rc::clone(tell);
            self.view.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                    told(Event::Content);
                    Ok(())
                })),
                &mut token,
            )?;
            let told = Rc::clone(tell);
            self.view.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |view, _| {
                    if let Some(view) = view {
                        told(Event::Title(text(|out| view.DocumentTitle(out))));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let told = Rc::clone(tell);
            self.view.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    // A page that crashes leaves the engine's own error page
                    // with a way to load it again; only the engine itself
                    // stopping is final.
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(args) = args {
                        args.ProcessFailedKind(&mut kind)?;
                        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                            told(Event::Gone);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )
        }
    }

    /// Goes to a saved address. Returns false when the page is there
    /// already.
    pub fn go(&self, address: &str) -> bool {
        *self.home.borrow_mut() = address.to_owned();
        // SAFETY: calls on this thread's own engine.
        unsafe {
            if text(|out| self.view.Source(out)) == address {
                return false;
            }
            self.view.Navigate(&HSTRING::from(address)).is_ok()
        }
    }

    pub fn resize(&self, width: i32, height: i32) {
        // SAFETY: as above.
        unsafe {
            let _ = self.controller.SetBounds(RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            });
        }
    }

    /// The window has moved: menus and lists open in the right place.
    pub fn moved(&self) {
        // SAFETY: as above.
        unsafe {
            let _ = self.controller.NotifyParentWindowPositionChanged();
        }
    }

    pub fn focus(&self) {
        // SAFETY: as above.
        unsafe {
            let _ = self
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    /// Draws the page or stops drawing it. A page that is not drawn is
    /// silent too.
    pub fn set_drawn(&self, drawn: bool) {
        // SAFETY: as above.
        unsafe {
            let _ = self.controller.SetIsVisible(drawn);
            if let Ok(view) = self.view.cast::<ICoreWebView2_8>() {
                let _ = view.SetIsMuted(!drawn);
            }
        }
    }

    /// Pauses a page that is not drawn: its scripts stop and its memory may
    /// be given up. Drawing it again wakes it.
    pub fn pause(&self) {
        // SAFETY: as above.
        unsafe {
            if let Ok(view) = self.view.cast::<ICoreWebView2_3>() {
                let mut paused = BOOL::default();
                if view.IsSuspended(&mut paused).is_ok() && !paused.as_bool() {
                    let _ = view
                        .TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
                }
            }
        }
    }

    pub fn close(&self) {
        // SAFETY: as above.
        unsafe {
            let _ = self.controller.Close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_stay_on_the_web_and_files_only_lead_to_files() {
        let site = "https://example.com/";
        assert!(may_visit("https://other.org/a", site));
        assert!(may_visit("HTTP://other.org", site));
        assert!(may_visit("about:blank", site));
        assert!(!may_visit("file:///C:/secret.txt", site));
        assert!(may_visit("file:///D:/b.html", "file:///D:/a.html"));
        for address in [
            "steam://run/1",
            "edge://settings",
            "javascript:alert(1)",
            "data:text/html,x",
            "about:flags",
            "ms-settings:",
            "",
        ] {
            assert!(!may_visit(address, site), "{address}");
        }
    }
}
