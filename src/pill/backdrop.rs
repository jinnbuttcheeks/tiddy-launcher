//! The live blur behind a glass capsule.
//!
//! Windows blurs what lies behind a window only through its composition
//! engine, with a host backdrop brush, and only in a window that asks for
//! it. Tiddy's own window draws through the graphics card, so the blur lives
//! in a second window: a borderless one that holds nothing but a sprite
//! painted with that brush, clipped to a rounded rectangle. Tiddy's window is
//! made a window it owns, which Windows always keeps just above its owner, so
//! the capsule is drawn over its own blur.
//!
//! The blur window is moved and resized to the capsule only when the capsule
//! changes, never on every frame, and is hidden whenever the capsule is the
//! resting sliver or a full-screen program is in front.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_HWNDPARENT, HWND_TOPMOST,
    IsWindowVisible, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    WM_NCHITTEST, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, w};
use windows_numerics::Vector2;

/// The blur window's handle, for hiding it from another thread; zero while
/// there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// "No border", for `DWMWA_BORDER_COLOR`.
const DWM_COLOR_NONE: u32 = 0xFFFF_FFFE;
/// What `WM_NCHITTEST` answers for a window the pointer passes through.
const HIT_TRANSPARENT: isize = -1;

/// The blur window and the composition objects that paint it.
pub struct Backdrop {
    window: HWND,
    /// Tiddy's window, which this one owns.
    owned: HWND,
    /// The composition engine needs a dispatcher queue on the thread that
    /// uses it; it is kept for as long as the blur exists.
    _queue: Option<DispatcherQueueController>,
    _compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    sprite: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
    /// Where the window was last put, in screen pixels, as
    /// `(x, y, width, height)`, and its corner radius in pixels.
    placed: Option<((i32, i32, i32, i32), f32)>,
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // The blur only shows; the pointer goes through it to whatever is
    // underneath, which is Tiddy's own window wherever the blur is seen.
    if message == WM_NCHITTEST {
        return LRESULT(HIT_TRANSPARENT);
    }
    // SAFETY: the arguments are passed on exactly as Windows gave them.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Backdrop {
    /// Makes the blur window, hidden, and makes `owned` (Tiddy's window)
    /// its owned window. Must be called on the thread that runs Tiddy's
    /// window, whose message loop then also serves this one. Returns `None`
    /// if any step fails, leaving nothing behind; the capsule then simply
    /// has no blur.
    pub fn create(owned: isize) -> Option<Self> {
        let owned = HWND(owned as *mut _);
        // SAFETY: the class structure is fully set up and its strings are
        // static; registering it a second time fails harmlessly.
        let window = unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                lpszClassName: w!("TiddyBackdrop"),
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                w!("TiddyBackdrop"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .ok()?
        };
        // SAFETY: the window was made just above on this thread, and is
        // destroyed again if anything fails.
        match unsafe { Self::fill(window, owned) } {
            Ok(backdrop) => {
                WINDOW.store(window.0 as isize, Ordering::Relaxed);
                Some(backdrop)
            }
            Err(_) => {
                // SAFETY: the window is this thread's own and nothing else
                // holds it.
                unsafe {
                    let _ = DestroyWindow(window);
                }
                None
            }
        }
    }

    /// Asks Windows for the host backdrop in `window`, builds the sprite
    /// that shows it, and makes `owned` the window's owned window.
    ///
    /// # Safety
    ///
    /// `window` must be a live window made on this thread.
    unsafe fn fill(window: HWND, owned: HWND) -> windows::core::Result<Self> {
        use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
            DispatcherQueueOptions,
        };
        // SAFETY: each attribute call passes a pointer to a value of exactly
        // the size given; the composition calls use objects made here.
        unsafe {
            let on: i32 = 1;
            DwmSetWindowAttribute(
                window,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const on).cast(),
                4,
            )?;
            let none = DWM_COLOR_NONE;
            let _ = DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, (&raw const none).cast(), 4);
            let square = DWMWCP_DONOTROUND.0;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const square).cast(),
                4,
            );

            // A queue may already exist on this thread; the compositor then
            // uses that one.
            let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })
            .ok();
            let compositor = Compositor::new()?;
            let interop: ICompositorDesktopInterop = compositor.cast()?;
            let target = interop.CreateDesktopWindowTarget(window, true)?;
            let root = compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            let sprite = compositor.CreateSpriteVisual()?;
            sprite.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            let clip = compositor.CreateRoundedRectangleGeometry()?;
            sprite.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
            root.Children()?.InsertAtTop(&sprite)?;

            // An owned window always stays above its owner, so Tiddy's
            // window is drawn over the blur wherever the two are moved.
            SetWindowLongPtrW(owned, GWLP_HWNDPARENT, window.0 as isize);
            let _ = SetWindowPos(
                owned,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            Ok(Self {
                window,
                owned,
                _queue: queue,
                _compositor: compositor,
                _target: target,
                root,
                sprite,
                clip,
                placed: None,
            })
        }
    }

    /// Puts the blur over `rect`, in screen pixels as
    /// `(x, y, width, height)`, rounded at the corners by `radius` pixels.
    /// Does nothing if that is where it already is.
    pub fn set_rect(&mut self, rect: (i32, i32, i32, i32), radius: f32) {
        if self.placed == Some((rect, radius)) {
            return;
        }
        self.placed = Some((rect, radius));
        let (x, y, width, height) = rect;
        let size = Vector2 {
            x: width.max(1) as f32,
            y: height.max(1) as f32,
        };
        // SAFETY: the window is this thread's own.
        unsafe {
            let _ = SetWindowPos(
                self.window,
                None,
                x,
                y,
                width.max(1),
                height.max(1),
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        let _ = self.root.SetSize(size);
        let _ = self.sprite.SetSize(size);
        let _ = self.clip.SetSize(size);
        let _ = self.clip.SetCornerRadius(Vector2 { x: radius, y: radius });
    }

    /// Shows the blur, without taking the keyboard.
    pub fn show(&self) {
        if !self.is_showing() {
            // SAFETY: the window is this thread's own.
            unsafe {
                let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// Hides the blur.
    pub fn hide(&self) {
        if self.is_showing() {
            // SAFETY: the window is this thread's own.
            unsafe {
                let _ = ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    /// True while the blur is on screen.
    pub fn is_showing(&self) -> bool {
        // SAFETY: IsWindowVisible accepts any window handle.
        unsafe { IsWindowVisible(self.window) }.as_bool()
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        WINDOW.store(0, Ordering::Relaxed);
        // SAFETY: destroying an owner destroys the windows it owns, so
        // Tiddy's window is released first; both calls tolerate a window
        // that has already gone.
        unsafe {
            SetWindowLongPtrW(self.owned, GWLP_HWNDPARENT, 0);
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Hides the blur from any thread, if there is one and it is showing. The
/// window's own thread does the hiding when it next reads its messages, so
/// this never waits on it.
pub fn hide_from_any_thread() {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    if window.is_invalid() {
        return;
    }
    // SAFETY: both calls accept any window handle and fail harmlessly for
    // one that has gone.
    unsafe {
        if IsWindowVisible(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_HIDE);
        }
    }
}
