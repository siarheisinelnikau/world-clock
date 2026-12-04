//! The launch intro window and the desktop cards' appearance that ends it.

use super::{App, app};
use crate::{
    canvas::{Canvas, GdiPlus, Layer},
    i18n::{LANGUAGES, Language, tr},
    intro::{self, Animation, Base, Frame, Palette, Scene},
    theme::{self, Theme},
    time, ui, window_geometry,
};
use std::{
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

pub(super) const CLASS: PCWSTR = w!("WorldClock.Intro.v1");
pub(super) const FRAME_TIMER: usize = 4;
pub(super) const PREVIEW_TIMER: usize = 5;
/// How long `--preview-intro` keeps the cards on screen before it exits.
const PREVIEW_HOLD_MS: u32 = 2500;
const USAGE: &str = "Usage: --preview-intro [--theme light|dark] [--language en|ru|fr|de|es|it]";

/// `--preview-intro`: plays the launch intro with the default clocks, isolated from the
/// saved settings and from a running instance, then exits.
pub(super) struct Preview {
    pub(super) theme: Option<Theme>,
    pub(super) language: Option<Language>,
}

impl Preview {
    pub(super) fn from_args() -> Result<Option<Self>, String> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.first().is_none_or(|arg| arg != "--preview-intro") {
            return Ok(None);
        }
        let mut preview = Self {
            theme: None,
            language: None,
        };
        let mut options = args[1..].iter().map(|arg| arg.to_str());
        while let Some(option) = options.next() {
            let value = options.next().flatten().ok_or(USAGE)?;
            match option {
                Some("--theme") => {
                    preview.theme = Some(match value {
                        "light" => Theme::Light,
                        "dark" => Theme::Dark,
                        _ => return Err(USAGE.into()),
                    })
                }
                Some("--language") => {
                    let index = ["en", "ru", "fr", "de", "es", "it"]
                        .iter()
                        .position(|code| *code == value)
                        .ok_or(USAGE)?;
                    preview.language = Some(LANGUAGES[index]);
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(Some(preview))
    }
}

pub(super) struct Intro {
    animation: Animation,
    window: HWND,
    origin: POINT,
    scale: f32,
    palette: Palette,
    caption: String,
    base: Base,
    cards_shown: bool,
    // Dropped in this order: the canvas draws into the layer, and both need GDI+.
    canvas: Option<Canvas>,
    layer: Option<Layer>,
    _gdiplus: GdiPlus,
}

impl Intro {
    fn render(&mut self, frame: Frame) -> bool {
        let Self {
            window,
            origin,
            scale,
            palette,
            caption,
            base,
            canvas: Some(canvas),
            layer: Some(layer),
            ..
        } = self
        else {
            return false;
        };
        let (scale, palette) = (*scale, *palette);
        let scene = Scene::new(frame, local_hours());
        base.lay(layer.pixels(), scene.base());
        let offset = intro::MARGIN * scale;
        canvas.transformed((offset, offset), (scale, scale), (0., 0.), |canvas| {
            scene.backdrop(canvas, palette)
        });
        canvas.flush();
        if let Some(((x, y), radius)) = scene.iris() {
            let (width, height) = (layer.width, layer.height);
            intro::cut_iris(
                layer.pixels(),
                width,
                height,
                (offset + x * scale, offset + y * scale),
                radius * scale,
            );
        }
        canvas.transformed((offset, offset), (scale, scale), (0., 0.), |canvas| {
            scene.foreground(canvas, palette, caption)
        });
        canvas.flush();
        layer.present(*window, *origin, frame.entry())
    }
}

fn local_hours() -> f32 {
    let now = time::local_now();
    now.wHour as f32 + now.wMinute as f32 / 60. + now.wSecond as f32 / 3600.
}

impl App {
    /// Shows the intro centred on the clocks' monitor; without it the clocks show at once.
    pub(super) unsafe fn start_intro(&self) {
        // SAFETY: called on the UI thread after the clock panel exists.
        if !unsafe { self.create_intro() } {
            unsafe { self.finish_intro() };
        }
    }

    unsafe fn create_intro(&self) -> bool {
        let Some(gdiplus) = GdiPlus::start() else {
            return false;
        };
        // SAFETY: every handle is created here on the UI thread and owned by the intro.
        unsafe {
            let monitor = MonitorFromWindow(self.hwnd.get(), MONITOR_DEFAULTTOPRIMARY);
            let work = window_geometry::work_area(monitor);
            let (mut dpi, mut unused) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
            let scale = dpi.max(96) as f32 / 96.;
            let width = ((intro::WIDTH + 2. * intro::MARGIN) * scale).round() as i32;
            let height = ((intro::HEIGHT + 2. * intro::MARGIN) * scale).round() as i32;
            let origin = POINT {
                x: work.left + (work.right - work.left - width) / 2,
                y: work.top + (work.bottom - work.top - height) / 2,
            };
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                w!("World Clock"),
                WS_POPUP,
                origin.x,
                origin.y,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if window.is_null() {
                return false;
            }
            let disabled: i32 = 1;
            DwmSetWindowAttribute(
                window,
                DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                (&disabled as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            let Some(mut layer) = Layer::new(width, height) else {
                DestroyWindow(window);
                return false;
            };
            let Some(mut canvas) = Canvas::over(&mut layer) else {
                DestroyWindow(window);
                return false;
            };
            let palette = Palette::for_theme(theme::current());
            let base = Base::draw(&mut canvas, &mut layer, palette, scale);
            let mut intro = Intro {
                animation: Animation::new(Instant::now()),
                window,
                origin,
                scale,
                palette,
                caption: tr("Time zones at a glance").into(),
                base,
                cards_shown: false,
                canvas: Some(canvas),
                layer: Some(layer),
                _gdiplus: gdiplus,
            };
            // The first frame is on the window before it shows, so nothing unpainted flashes.
            if !intro.render(Frame::at(0.)) {
                drop(intro);
                DestroyWindow(window);
                return false;
            }
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
            // The intro's clock starts once its window is on screen.
            intro.animation = Animation::new(Instant::now());
            intro.cards_shown = self.show_intro_cards();
            *self.intro.borrow_mut() = Some(intro);
            SetTimer(self.hwnd.get(), FRAME_TIMER, intro::FRAME_MS, None) != 0
        }
    }

    /// Advances the intro to the wall clock; driven by the clock panel's frame timer.
    pub(super) unsafe fn intro_frame(&self) {
        let mut closing = null_mut();
        let (frame, finished, cards, closed) = {
            let Ok(mut slot) = self.intro.try_borrow_mut() else {
                return;
            };
            let Some(intro) = slot.as_mut() else {
                // SAFETY: the timer belongs to the clock panel.
                unsafe { KillTimer(self.hwnd.get(), FRAME_TIMER) };
                return;
            };
            let finished = intro.animation.advance(Instant::now());
            let frame = intro.animation.frame();
            if !intro.window.is_null() {
                if frame.opened() {
                    closing = std::mem::replace(&mut intro.window, null_mut());
                    intro.canvas = None;
                    intro.layer = None;
                } else {
                    intro.render(frame);
                }
            }
            (frame, finished, intro.cards_shown, intro.window.is_null())
        };
        // SAFETY: UI-thread handles owned by this app.
        unsafe {
            if cards && frame.cards_shown() {
                self.paint_intro_cards(frame);
            }
            if !closing.is_null() {
                DestroyWindow(closing);
            }
            // The window that regains activation must not cover the arriving cards. Another
            // thread's window may take it a little later, so the cards stay raised each frame.
            if cards && closed {
                self.raise_cards();
            }
            if finished {
                self.finish_intro();
            }
        }
    }

    unsafe fn paint_intro_cards(&self, frame: Frame) {
        let config = self.settings.borrow();
        let count = config.clocks.iter().filter(|clock| clock.desktop).count();
        // SAFETY: the clock panel is a live layered window of this thread.
        let painted = unsafe {
            ui::render_desktop_revealed(
                self.hwnd.get(),
                &config,
                &self.zones,
                self.moving.get(),
                &|ordinal| frame.card(ordinal, count),
            )
        };
        if !painted {
            self.desktop_refresh.invalidate();
        }
    }

    /// Shows the clock panel with every card still hidden, above ordinary windows so the
    /// cards can be seen arriving; later activations cover them as usual.
    unsafe fn show_intro_cards(&self) -> bool {
        self.intro_hides_cards.set(false);
        let shown = {
            let config = self.settings.borrow();
            config.visible && config.clocks.iter().any(|clock| clock.desktop)
        };
        if shown {
            // SAFETY: the clock panel is a live window of this thread.
            unsafe {
                self.paint_intro_cards(Frame::at(0.));
                ShowWindow(self.hwnd.get(), SW_SHOWNOACTIVATE);
                self.raise_cards();
                self.sync_animation_timer();
            }
        }
        shown
    }

    unsafe fn raise_cards(&self) {
        let topmost = self.settings.borrow().topmost;
        // SAFETY: the clock panel is a live window of this thread.
        unsafe {
            SetWindowPos(
                self.hwnd.get(),
                if topmost { HWND_TOPMOST } else { HWND_TOP },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Runs the ending at once: a click or key on the intro.
    pub(super) fn skip_intro(&self) {
        if let Ok(mut slot) = self.intro.try_borrow_mut()
            && let Some(intro) = slot.as_mut()
        {
            intro.animation.dismiss(Instant::now());
        }
    }

    pub(super) fn intro_active(&self) -> bool {
        self.intro
            .try_borrow()
            .map_or(true, |intro| intro.is_some())
    }

    /// Removes the intro while the app quits.
    pub(super) unsafe fn close_intro(&self) {
        self.intro_hides_cards.set(false);
        let intro = self
            .intro
            .try_borrow_mut()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(intro) = intro {
            let window = intro.window;
            drop(intro);
            // SAFETY: UI-thread handles owned by this app.
            unsafe {
                KillTimer(self.hwnd.get(), FRAME_TIMER);
                if !window.is_null() {
                    DestroyWindow(window);
                }
            }
        }
    }

    /// Removes the intro and leaves the clocks in their normal state.
    pub(super) unsafe fn finish_intro(&self) {
        let intro = self
            .intro
            .try_borrow_mut()
            .ok()
            .and_then(|mut slot| slot.take());
        let hidden = self.intro_hides_cards.replace(false);
        if intro.is_none() && !hidden {
            return;
        }
        let (window, cards_shown) = intro.as_ref().map_or((null_mut(), false), |intro| {
            (intro.window, intro.cards_shown)
        });
        drop(intro);
        // SAFETY: UI-thread handles owned by this app.
        unsafe {
            KillTimer(self.hwnd.get(), FRAME_TIMER);
            if !window.is_null() {
                DestroyWindow(window);
            }
            if cards_shown {
                self.raise_cards();
            }
            self.desktop_refresh.invalidate();
            if cards_shown {
                self.paint_desktop(true);
            } else {
                self.position_desktop(false);
            }
            self.sync_animation_timer();
            if self.preview_intro {
                SetTimer(self.hwnd.get(), PREVIEW_TIMER, PREVIEW_HOLD_MS, None);
            }
        }
    }
}

pub(super) unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: standard window procedure for this thread's intro window.
    unsafe {
        match msg {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_KEYDOWN | WM_CLOSE => {
                app().skip_intro();
                0
            }
            WM_PAINT => {
                // UpdateLayeredWindow keeps the complete frame on screen.
                let mut paint = zeroed();
                BeginPaint(hwnd, &mut paint);
                EndPaint(hwnd, &paint);
                0
            }
            WM_ERASEBKGND => 1,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
