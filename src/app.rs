use crate::{
    appearance::{self, CardStyle},
    desktop,
    i18n::{self, LANGUAGES, tr},
    instance,
    render::{self, Cadence, RefreshGate},
    reservation,
    settings::{self, Clock, MAX_CLOCKS, Profile, Settings},
    taskbar::{self, Location, Tracker},
    taskbar_effects::{self, BackdropFade},
    theme::{self, Theme},
    time::{self, Zone, wide},
    ui, updates,
    window_geometry::{self, Anchor},
};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    rc::Rc,
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const TRAY_CLASS: windows_sys::core::PCWSTR = w!("WorldClock.Tray.v1");
const EDIT_CLASS: windows_sys::core::PCWSTR = w!("WorldClock.Settings.v1");
const TASKBAR_CLASS: windows_sys::core::PCWSTR = w!("WorldClock.Taskbar.v2");
const POSITION: i32 = 232;
const APPEARANCE: i32 = 233;
const MOVE: u32 = 104;
const TRAY_MSG: u32 = WM_APP + 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const SHOW: u32 = 100;
const SETTINGS: u32 = 101;
const UPDATES: u32 = 105;
const TOPMOST: u32 = 102;
const QUIT: u32 = 103;
const LIST: i32 = 200;
const ADD: i32 = 201;
const REMOVE: i32 = 202;
const UP: i32 = 203;
const DOWN: i32 = 204;
const ZONE: i32 = 210;
const LABEL: i32 = 211;
const DESKTOP: i32 = 212;
const TRAY: i32 = 213;
const ZONE_SEARCH: i32 = 214;
const CLEAR_SEARCH: i32 = 215;
const TWELVE: i32 = 220;
const SECONDS: i32 = 221;
const ONTOP: i32 = 222;
const STARTUP: i32 = 223;
const SAVE: i32 = 230;
const CANCEL: i32 = 231;
const UPDATE_SETTINGS: i32 = 234;
const LANGUAGE: i32 = 235;
const THEME: i32 = 236;
const TASKBAR_PLACEMENT: i32 = 237;
const TASKBAR_BACKGROUND: i32 = 238;
const TASKBAR_HINT: i32 = 239;
const INTRO: i32 = 224;
mod intro_window;
mod preferences_diagnostic;
mod update_window;

thread_local! { static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) }; }
fn app() -> Rc<App> {
    APP.with(|a| a.borrow().as_ref().expect("app initialized").clone())
}

struct Editor {
    draft: RefCell<Settings>,
    selected: Cell<usize>,
    loading: Cell<bool>,
    font: Cell<HFONT>,
    font_dpi: Cell<u32>,
    heading_font: Cell<HFONT>,
    heading: HWND,
    controls: Vec<(i32, HWND)>,
    layout: Vec<(HWND, RECT)>,
    translations: Vec<(HWND, String)>,
    startup: bool,
}
impl Editor {
    fn control(&self, id: i32) -> HWND {
        self.controls
            .iter()
            .find(|(i, _)| *i == id)
            .map_or(null_mut(), |(_, h)| *h)
    }
}

struct App {
    isolated: bool,
    preview_intro: bool,
    intro: RefCell<Option<intro_window::Intro>>,
    /// Keeps the desktop cards hidden until the launch intro reveals them.
    intro_hides_cards: Cell<bool>,
    profile: Option<Profile>,
    accepts_relaunch: Cell<bool>,
    opening_editor: Cell<bool>,
    taskbar_diagnostic: bool,
    reservation: RefCell<reservation::Controller>,
    reservation_hint: RefCell<String>,
    diagnostic: RefCell<Option<crate::render_diagnostic::Diagnostic>>,
    updates: RefCell<rust_auto_updator::Controller>,
    update_window: update_window::View,
    small_icon: HICON,
    settings: RefCell<Settings>,
    zones: Vec<Zone>,
    hwnd: Cell<HWND>,
    tray_hwnd: Cell<HWND>,
    editor_hwnd: Cell<HWND>,
    editor: RefCell<Option<Rc<Editor>>>,
    tray_ids: RefCell<Vec<u32>>,
    minute: Cell<i64>,
    moving: Cell<bool>,
    bar_hwnd: Cell<HWND>,
    stacking_guard: RefCell<Option<taskbar::StackingGuard>>,
    tracker: Tracker,
    location: Cell<Option<Location>>,
    ticks: Cell<u32>,
    desktop_refresh: RefreshGate,
    sweep_timer: Cell<bool>,
    bar_page: Cell<usize>,
    bar_backdrop: RefCell<BackdropFade>,
    bar_backdrop_value: Cell<f32>,
    bar_fade_timer: Cell<bool>,
    taskbar_created: u32,
}

fn error(hwnd: HWND, message: &str) {
    unsafe {
        MessageBoxW(
            hwnd,
            wide(tr(message)).as_ptr(),
            w!("World Clock"),
            MB_OK | MB_ICONERROR,
        );
    }
}

unsafe fn populate_zone_choices(combo: HWND, zones: &[Zone], query: &str, current: &str) {
    unsafe {
        SendMessageW(combo, WM_SETREDRAW, 0, 0);
        SendMessageW(combo, CB_RESETCONTENT, 0, 0);
        let matches: Vec<_> = zones
            .iter()
            .enumerate()
            .filter(|(_, zone)| zone.matches(query))
            .collect();
        let mut selection = 0;
        if !matches.iter().any(|(_, zone)| zone.key == current) {
            let prompt = if matches.is_empty() {
                "No matching time zones"
            } else {
                "Select a result to change the time zone"
            };
            let row = SendMessageW(combo, CB_ADDSTRING, 0, wide(tr(prompt)).as_ptr() as isize);
            if row >= 0 {
                SendMessageW(combo, CB_SETITEMDATA, row as usize, -1);
            }
        }
        for (index, zone) in &matches {
            let row = SendMessageW(
                combo,
                CB_ADDSTRING,
                0,
                wide(if zone.key == "@local" {
                    tr("Local — follow Windows time zone")
                } else {
                    &zone.display
                })
                .as_ptr() as isize,
            );
            if row >= 0 {
                // Filtered row numbers are different from the original Windows zone indexes.
                SendMessageW(combo, CB_SETITEMDATA, row as usize, *index as isize);
                if zone.key == current {
                    selection = row as usize;
                }
            }
        }
        SendMessageW(combo, CB_SETCURSEL, selection, 0);
        EnableWindow(combo, !matches.is_empty() as i32);
        SendMessageW(combo, WM_SETREDRAW, 1, 0);
        InvalidateRect(combo, null(), 1);
    }
}

unsafe fn selected_zone_index(combo: HWND) -> Option<usize> {
    unsafe {
        let row = SendMessageW(combo, CB_GETCURSEL, 0, 0);
        if row < 0 {
            return None;
        }
        let index = SendMessageW(combo, CB_GETITEMDATA, row as usize, 0);
        (index >= 0).then_some(index as usize)
    }
}

pub fn run() {
    let diagnostic = match crate::render_diagnostic::Diagnostic::from_args() {
        Ok(value) => value,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
    let capture = match crate::capture::Capture::from_args() {
        Ok(value) => value,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let preferences = match preferences_diagnostic::Probe::from_args() {
        Ok(probe) => probe,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let preview = match intro_window::Preview::from_args() {
        Ok(preview) => preview,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let isolated =
        diagnostic.is_some() || capture.is_some() || preferences.is_some() || preview.is_some();
    let profile = preferences
        .as_ref()
        .map(|probe| probe.profile.clone())
        .or_else(|| (!isolated).then(Profile::default));
    let _primary = if isolated {
        None
    } else {
        match instance::acquire() {
            Ok(Some(primary)) => Some(primary),
            Ok(None) => return,
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                eprintln!("{error}");
                std::process::exit(1);
            }
            Err(cause) => {
                eprintln!("{cause}");
                error(null_mut(), "World Clock could not start.");
                return;
            }
        }
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        });
        let instance = GetModuleHandleW(null());
        let main_class = if isolated {
            w!("WorldClock.RenderDiagnostic")
        } else {
            instance::WINDOW_CLASS
        };
        let mut icon = null_mut();
        let mut small_icon = null_mut();
        if LoadIconMetric(instance, 1usize as _, LIM_LARGE, &mut icon) < 0
            || LoadIconMetric(instance, 1usize as _, LIM_SMALL, &mut small_icon) < 0
        {
            error(null_mut(), "Could not load the embedded application icons.");
            return;
        }
        for (class, proc, background) in [
            (
                TRAY_CLASS,
                Some(tray_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                null_mut(),
            ),
            (
                TASKBAR_CLASS,
                Some(taskbar_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                null_mut(),
            ),
            (
                main_class,
                Some(desktop_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                null_mut(),
            ),
            (
                update_window::CLASS,
                Some(update_window::window_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                null_mut(),
            ),
            (
                intro_window::CLASS,
                Some(intro_window::window_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                null_mut(),
            ),
            (
                EDIT_CLASS,
                Some(editor_proc as unsafe extern "system" fn(_, _, _, _) -> _),
                (COLOR_WINDOW + 1) as HBRUSH,
            ),
        ] {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: proc,
                hInstance: instance,
                hIcon: icon,
                hIconSm: small_icon,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: background,
                lpszClassName: class,
                ..zeroed()
            };
            if RegisterClassExW(&wc) == 0 {
                error(null_mut(), "Could not create the application window.");
                return;
            }
        }
        let zones = time::zones();
        let mut config = profile.as_ref().map(Profile::load).unwrap_or_default();
        if isolated {
            config.check_updates_on_startup = false;
        }
        let taskbar_diagnostic = diagnostic.as_ref().is_some_and(|mode| mode.taskbar);
        if taskbar_diagnostic {
            config.taskbar_placement = settings::TaskbarPlacement::Overlay;
        }
        if let Some(capture) = &capture {
            config.language = capture.language;
            config.theme = capture.theme;
            config.taskbar_placement = settings::TaskbarPlacement::Reserve;
        }
        if let Some(preview) = &preview {
            config.language = preview.language.unwrap_or(config.language);
            config.theme = preview.theme.unwrap_or(config.theme);
        }
        config
            .clocks
            .retain(|c| zones.iter().any(|z| z.key == c.zone));
        if config.clocks.is_empty() {
            config = Settings::default();
            config
                .clocks
                .retain(|c| zones.iter().any(|z| z.key == c.zone));
        }
        i18n::set_language(config.language);
        theme::set_theme(config.theme);
        render::refresh_motion_preference();
        if !isolated {
            settings::refresh_startup_command();
        }
        // The launch intro respects Windows' animation preference and is not played at sign-in;
        // a preview always plays.
        let play_intro = preview.is_some()
            || (!isolated
                && config.show_intro
                && render::motion_enabled()
                && !std::env::args()
                    .any(|arg| arg == "--settings" || arg == settings::AUTOSTART_ARG));
        let state = Rc::new(App {
            isolated,
            preview_intro: preview.is_some(),
            intro: RefCell::new(None),
            intro_hides_cards: Cell::new(play_intro),
            profile,
            accepts_relaunch: Cell::new(false),
            opening_editor: Cell::new(false),
            taskbar_diagnostic,
            reservation: RefCell::new(reservation::Controller::default()),
            reservation_hint: RefCell::new(String::new()),
            diagnostic: RefCell::new(diagnostic),
            updates: RefCell::new(rust_auto_updator::Controller::disabled(
                env!("CARGO_PKG_VERSION"),
                "Starting update worker.",
            )),
            update_window: update_window::View::default(),
            small_icon,
            settings: RefCell::new(config),
            zones,
            hwnd: Cell::new(null_mut()),
            tray_hwnd: Cell::new(null_mut()),
            editor_hwnd: Cell::new(null_mut()),
            editor: RefCell::new(None),
            tray_ids: RefCell::new(Vec::new()),
            minute: Cell::new(-1),
            moving: Cell::new(false),
            bar_hwnd: Cell::new(null_mut()),
            stacking_guard: RefCell::new(None),
            tracker: if isolated {
                Tracker::disabled()
            } else {
                Tracker::start()
            },
            location: Cell::new(None),
            ticks: Cell::new(0),
            desktop_refresh: RefreshGate::default(),
            sweep_timer: Cell::new(false),
            bar_page: Cell::new(usize::MAX),
            bar_backdrop: RefCell::new(BackdropFade::default()),
            bar_backdrop_value: Cell::new(0.0),
            bar_fade_timer: Cell::new(false),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        });
        APP.with(|a| *a.borrow_mut() = Some(state.clone()));
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            main_class,
            w!("World Clock"),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            ui::WIDTH,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            error(null_mut(), "Could not create the clock panel.");
            return;
        }
        state.hwnd.set(hwnd);
        // The menu needs an activatable owner independent of the click-through
        // clock panel. Activating the panel to open a menu also raises the clocks.
        let tray_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            TRAY_CLASS,
            w!("World Clock Tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if tray_hwnd.is_null() {
            error(hwnd, "Could not create the notification-area host.");
            DestroyWindow(hwnd);
            return;
        }
        state.tray_hwnd.set(tray_hwnd);
        if taskbar_diagnostic {
            state.bar_hwnd.set(hwnd);
        }
        if let Some(capture) = capture {
            let result = if capture.taskbar {
                ui::capture_taskbar(&capture.path, capture.theme)
            } else {
                state.create_editor(false);
                capture.save(state.editor_hwnd.get())
            };
            if !state.editor_hwnd.get().is_null() {
                DestroyWindow(state.editor_hwnd.get());
            }
            DestroyWindow(hwnd);
            APP.with(|a| *a.borrow_mut() = None);
            DestroyIcon(icon);
            DestroyIcon(small_icon);
            if let Err(error) = result {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        if let Some(probe) = preferences {
            state.position_desktop(true);
            let result = probe.verify(&state);
            DestroyWindow(hwnd);
            APP.with(|a| *a.borrow_mut() = None);
            DestroyIcon(icon);
            DestroyIcon(small_icon);
            if let Err(error) = result {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        let _desktop_guard = (!isolated).then(|| desktop::DesktopGuard::start(hwnd));
        let excluded: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_EXCLUDED_FROM_PEEK as u32,
            &excluded as *const _ as _,
            size_of::<i32>() as u32,
        );
        if !isolated {
            let wake_window = hwnd as usize;
            let controller = updates::config().and_then(|config| {
                rust_auto_updator::Controller::new(config, move || {
                    // Post only a wake message; hidden windows do not need a paint.
                    PostMessageW(wake_window as HWND, updates::WAKE, 0, 0);
                })
            });
            *state.updates.borrow_mut() = controller.unwrap_or_else(|error| {
                rust_auto_updator::Controller::disabled(env!("CARGO_PKG_VERSION"), &error)
            });
            let bar = state.taskbar_window();
            if bar.is_null() {
                error(hwnd, "Could not create the taskbar clock.");
                DestroyWindow(hwnd);
                return;
            }
        }
        state.position_desktop(true);
        state.update_tray(true);
        if state.settings.borrow().visible && !state.intro_hides_cards.get() {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        if state.diagnostic.borrow().is_some() && !taskbar_diagnostic {
            let checks = state.verify_tray_activation();
            state
                .diagnostic
                .borrow_mut()
                .as_mut()
                .unwrap()
                .tray_activation_checks = checks;
        }
        if let Some(diagnostic) = state.diagnostic.borrow_mut().as_mut() {
            diagnostic.begin();
        }
        if std::env::args().any(|s| s == "--settings") {
            state.open_editor();
        }
        if play_intro {
            state.start_intro();
        }
        SetTimer(hwnd, 1, 250, None);
        state.poll_updates();
        state.accepts_relaunch.set(!isolated);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let editor = state.editor_hwnd.get();
            if !editor.is_null() && IsDialogMessageW(editor, &msg) != 0 {
                continue;
            }
            let updates = state.update_window.hwnd.get();
            if !updates.is_null() && IsDialogMessageW(updates, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        state.clear_tray();
        APP.with(|a| *a.borrow_mut() = None);
        DestroyIcon(icon);
        DestroyIcon(small_icon);
    }
}

impl App {
    unsafe fn sync_animation_timer(&self) {
        unsafe {
            let config = self.settings.borrow();
            let active = IsWindowVisible(self.hwnd.get()) != 0
                && config.clocks.iter().any(|clock| {
                    clock.desktop
                        && Cadence::for_style(
                            &clock.style,
                            config.seconds,
                            render::motion_enabled(),
                        ) == Cadence::Sweep
                });
            if self.sweep_timer.replace(active) != active {
                if active {
                    SetTimer(self.hwnd.get(), 2, 50, None);
                } else {
                    KillTimer(self.hwnd.get(), 2);
                }
            }
        }
    }

    unsafe fn paint_desktop(&self, force: bool) {
        // The launch intro paints the cards while they appear.
        if self.taskbar_diagnostic || self.intro_active() {
            return;
        }
        unsafe {
            self.sync_animation_timer();
            let config = self.settings.borrow();
            let cadence = if force || IsWindowVisible(self.hwnd.get()) != 0 {
                config
                    .clocks
                    .iter()
                    .filter(|c| c.desktop)
                    .map(|c| Cadence::for_style(&c.style, config.seconds, render::motion_enabled()))
                    .max()
            } else {
                None
            };
            let due = self.desktop_refresh.due(cadence, &time::utc_now());
            if (force || due)
                && !ui::render_desktop(self.hwnd.get(), &config, &self.zones, self.moving.get())
            {
                self.desktop_refresh.invalidate();
            }
        }
    }

    unsafe fn taskbar_window(&self) -> HWND {
        unsafe {
            let existing = self.bar_hwnd.get();
            if !existing.is_null() && IsWindow(existing) != 0 {
                return existing;
            }
            let owner = taskbar::native_bar().map_or(null_mut(), |(hwnd, _)| hwnd);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                TASKBAR_CLASS,
                w!("World Clock — Taskbar"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            self.bar_hwnd.set(hwnd);
            if !hwnd.is_null() {
                self.stacking_guard.borrow_mut().take();
                *self.stacking_guard.borrow_mut() = Some(taskbar::StackingGuard::start(hwnd));
            }
            hwnd
        }
    }

    fn desktop_config(&self) -> Settings {
        self.settings.borrow().clone()
    }
    fn persist(&self) {
        if let Err(e) = self.save_config(&self.settings.borrow()) {
            error(self.hwnd.get(), &e);
        }
    }

    fn save_config(&self, config: &Settings) -> Result<(), String> {
        self.profile
            .as_ref()
            .map_or(Ok(()), |profile| profile.save(config))
    }

    unsafe fn position_desktop(&self, restore: bool) {
        if self.taskbar_diagnostic {
            unsafe { self.update_taskbar(true) };
            return;
        }
        unsafe {
            let hwnd = self.hwnd.get();
            let config = self.desktop_config();
            if hwnd.is_null() {
                return;
            }
            let monitor = if restore && config.x != i32::MIN {
                MonitorFromPoint(
                    POINT {
                        x: config.x,
                        y: config.y,
                    },
                    MONITOR_DEFAULTTONEAREST,
                )
            } else {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
            };
            let work = window_geometry::work_area(monitor);
            if restore {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    work.left + 16,
                    work.top + 16,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let dpi = GetDpiForWindow(hwnd).max(96);
            let (width, height, _) =
                ui::desktop_size(&config, dpi, work.bottom - work.top - ui::px(24, dpi));
            let width = width.min((work.right - work.left).max(1));
            let height = height.min((work.bottom - work.top).max(1));
            let mut current: RECT = zeroed();
            GetWindowRect(hwnd, &mut current);
            let (x, y) = if restore {
                if config.x == i32::MIN {
                    (
                        work.right - width - ui::px(24, dpi),
                        work.top + ui::px(32, dpi),
                    )
                } else {
                    (config.x, config.y)
                }
            } else {
                (current.left, current.top)
            };
            let x = x.clamp(work.left, (work.right - width).max(work.left));
            let y = y.clamp(work.top, (work.bottom - height).max(work.top));
            SetWindowPos(
                hwnd,
                if self.moving.get() || config.topmost {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                },
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE,
            );
            self.paint_desktop(true);
            ShowWindow(
                hwnd,
                if config.visible
                    && config.clocks.iter().any(|c| c.desktop)
                    && !self.intro_hides_cards.get()
                {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_HIDE
                },
            );
            self.sync_animation_timer();
            desktop::keep_above_desktop(hwnd);
        }
    }

    unsafe fn move_desktop(&self) {
        unsafe {
            let moving = !self.moving.get();
            self.moving.set(moving);
            let hwnd = self.hwnd.get();
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                if moving {
                    style & !WS_EX_TRANSPARENT
                } else {
                    style | WS_EX_TRANSPARENT
                } as isize,
            );
            if moving {
                self.settings.borrow_mut().visible = true;
            }
            SetWindowPos(
                hwnd,
                if moving || self.settings.borrow().topmost {
                    HWND_TOPMOST
                } else {
                    HWND_BOTTOM
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            self.paint_desktop(true);
            if moving {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            self.sync_animation_timer();
            desktop::keep_above_desktop(hwnd);
            if !moving {
                self.remember_desktop_position();
            }
        }
    }

    unsafe fn remember_desktop_position(&self) {
        unsafe {
            let hwnd = self.hwnd.get();
            let mut bounds = RECT::default();
            if IsIconic(hwnd) != 0
                || GetWindowRect(hwnd, &mut bounds) == 0
                || MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL).is_null()
            {
                return;
            }
            let mut settings = self.settings.borrow_mut();
            settings.x = bounds.left;
            settings.y = bounds.top;
            drop(settings);
            self.persist();
        }
    }

    unsafe fn sync_taskbar_fade_timer(&self, active: bool) {
        unsafe {
            if self.bar_fade_timer.replace(active) != active {
                if active {
                    SetTimer(self.hwnd.get(), 3, 15, None);
                } else {
                    KillTimer(self.hwnd.get(), 3);
                }
            }
        }
    }

    unsafe fn hide_taskbar(&self, hwnd: HWND) {
        unsafe {
            self.sync_taskbar_fade_timer(false);
            ShowWindow(hwnd, SW_HIDE);
        }
    }

    unsafe fn update_reservation_hint(&self) {
        unsafe {
            if let Some(editor) = self.editor() {
                let message = tr(self.reservation.borrow().message()).to_owned();
                if *self.reservation_hint.borrow() != message {
                    SetWindowTextW(editor.control(TASKBAR_HINT), wide(&message).as_ptr());
                    *self.reservation_hint.borrow_mut() = message;
                }
            }
        }
    }

    unsafe fn configure_reservation(
        &self,
        config: &Settings,
        location: Location,
        bar: HWND,
        dpi: u32,
    ) {
        let count = config.clocks.iter().filter(|clock| clock.tray).count();
        let mut controller = self.reservation.borrow_mut();
        if config.taskbar_placement == settings::TaskbarPlacement::Reserve && count != 0 {
            if let Some((lane, _)) =
                taskbar::clock_lane(location, count, dpi, config.taskbar_placement)
            {
                controller.request(Some(reservation::Request {
                    bar: bar as usize,
                    pixels: lane.right - lane.left + ui::px(20, dpi),
                    available: location.tray.left - location.bar.left,
                    dpi,
                }));
            } else {
                controller.fail("Space reservation requires a horizontal Windows 11 taskbar with enough room for clocks.");
            }
        } else {
            controller.request(None);
        }
        drop(controller);
        unsafe {
            self.update_reservation_hint();
        }
    }

    unsafe fn update_taskbar(&self, redraw: bool) {
        if self.taskbar_diagnostic {
            unsafe {
                let config = self.settings.borrow();
                if !config.visible || IsIconic(self.hwnd.get()) != 0 {
                    self.sync_taskbar_fade_timer(false);
                    return;
                }
                self.paint_taskbar(
                    Location {
                        bar: ui::rect(100, 100, 800, 48),
                        tray: ui::rect(800, 100, 100, 48),
                        buttons_end: 788,
                        foreground: 0xf5f5f5,
                    },
                    &config,
                    96,
                    redraw,
                );
            }
            return;
        }
        if self.isolated {
            return;
        }
        unsafe {
            let mut changed = false;
            while let Ok(location) = self.tracker.rx.try_recv() {
                changed |= !taskbar::same_location(self.location.get(), location);
                self.location.set(location);
            }
            let hwnd = self.taskbar_window();
            if hwnd.is_null() {
                return;
            }
            let config = self.settings.borrow().clone();
            let Some(location) = self.location.get() else {
                self.reservation.borrow_mut().request(None);
                self.hide_taskbar(hwnd);
                return;
            };
            let Some((native_bar, native_bounds)) = taskbar::native_bar() else {
                self.reservation.borrow_mut().request(None);
                self.hide_taskbar(hwnd);
                return;
            };
            taskbar::attach_overlay_owner(hwnd, native_bar);
            // Cached accessibility data is safe only while the real bar stays put.
            if !taskbar::same_rect(location.bar, native_bounds) {
                self.hide_taskbar(hwnd);
                return;
            }
            let r = location.bar;
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut mi);
            let screen = mi.rcMonitor;
            let foreground = GetForegroundWindow();
            let mut front: RECT = zeroed();
            GetWindowRect(foreground, &mut front);
            DwmGetWindowAttribute(
                foreground,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut front as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            );
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(
                foreground,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                size_of::<u32>() as u32,
            );
            let mut class = [0u16; 128];
            GetClassNameW(foreground, class.as_mut_ptr(), 128);
            let class = time::unw(&class);
            let mut foreground_pid = 0;
            let mut shell_pid = 0;
            GetWindowThreadProcessId(foreground, &mut foreground_pid);
            GetWindowThreadProcessId(native_bar, &mut shell_pid);
            let shell = (shell_pid != 0 && foreground_pid == shell_pid)
                || matches!(
                    class.as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "MultitaskingViewFrame"
                        | "TaskSwitcherWnd"
                );
            let fullscreen = !foreground.is_null()
                && foreground != self.editor_hwnd.get()
                && foreground != self.hwnd.get()
                && cloaked == 0
                && taskbar::fullscreen_bounds(
                    front,
                    screen,
                    IsZoomed(foreground) != 0
                        && GetWindowLongPtrW(foreground, GWL_STYLE) as u32 & WS_CAPTION != 0,
                    shell,
                );
            let dpi = GetDpiForWindow(native_bar).max(96);
            self.configure_reservation(&config, location, native_bar, dpi);
            if !config.clocks.iter().any(|c| c.tray)
                || taskbar::visible_thickness(r, screen) < ui::px(12, dpi)
                || fullscreen
            {
                self.hide_taskbar(hwnd);
                return;
            }
            let mut rendered_config = config;
            if rendered_config.taskbar_placement == settings::TaskbarPlacement::Reserve
                && !self.reservation.borrow().ready()
            {
                rendered_config.taskbar_placement = settings::TaskbarPlacement::Hide;
            }
            if !self.paint_taskbar(location, &rendered_config, dpi, changed || redraw) {
                return;
            }
            // Pixel content, position and size were uploaded together; only raise/show here.
            if IsWindowVisible(hwnd) == 0 || !taskbar::above(hwnd, native_bar) {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                );
            }
        }
    }

    unsafe fn paint_taskbar(
        &self,
        location: Location,
        config: &Settings,
        dpi: u32,
        redraw: bool,
    ) -> bool {
        unsafe {
            let hwnd = self.bar_hwnd.get();
            let Some((r, slots)) = crate::taskbar::clock_lane(
                location,
                config.clocks.iter().filter(|c| c.tray).count(),
                dpi,
                config.taskbar_placement,
            ) else {
                self.hide_taskbar(hwnd);
                return false;
            };
            let visible = IsWindowVisible(hwnd) != 0;
            let now = Instant::now();
            let mut fade = self.bar_backdrop.borrow_mut();
            fade.retarget(
                taskbar_effects::backdrop_target(
                    config.taskbar_text_background,
                    location.foreground,
                ),
                now,
                visible && render::motion_enabled(),
            );
            let backdrop = fade.value(now);
            self.sync_taskbar_fade_timer(fade.active(now));
            drop(fade);
            let count = config.clocks.iter().filter(|c| c.tray).count();
            let page = (self.ticks.get() as usize / 24) % count.div_ceil(slots).max(1);
            let mut previous: RECT = zeroed();
            GetWindowRect(hwnd, &mut previous);
            if (redraw
                || self.bar_page.get() != page
                || self.bar_backdrop_value.get() != backdrop
                || !visible
                || !taskbar::same_rect(previous, r))
                && !ui::render_taskbar(hwnd, config, &self.zones, location, page, dpi, backdrop)
            {
                self.sync_taskbar_fade_timer(false);
                return false;
            }
            self.bar_backdrop_value.set(backdrop);
            self.bar_page.set(page);
            if !visible {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            true
        }
    }

    unsafe fn verify_overlays(&self) {
        unsafe {
            let desktop = self.hwnd.get();
            let bar = self.bar_hwnd.get();
            let check = |hwnd: HWND| {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let mut r: RECT = zeroed();
                GetWindowRect(hwnd, &mut r);
                let mut hits_self = false;
                for y in (r.top..r.bottom).step_by(3) {
                    for x in (r.left..r.right).step_by(3) {
                        if WindowFromPoint(POINT { x, y }) == hwnd {
                            hits_self = true;
                        }
                    }
                }
                (
                    style & WS_EX_TRANSPARENT != 0,
                    style & WS_EX_NOACTIVATE != 0,
                    hits_self,
                )
            };
            SetWindowPos(
                desktop,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let desktop_result = check(desktop);
            let bar_result = check(bar);
            let mut before: RECT = zeroed();
            GetWindowRect(desktop, &mut before);
            self.move_desktop();
            SendMessageW(desktop, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
            let mut after: RECT = zeroed();
            GetWindowRect(desktop, &mut after);
            let stable = (before.left, before.top, before.right, before.bottom)
                == (after.left, after.top, after.right, after.bottom);
            if !self.settings.borrow().topmost && !self.moving.get() {
                SetWindowPos(
                    desktop,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let mut report = format!(
                "desktop (transparent, noactivate, intercepts input): {desktop_result:?}\ntaskbar (transparent, noactivate, intercepts input): {bar_result:?}\nnotification icons: {}\n",
                self.tray_ids.borrow().len()
            );
            if let Some(l) = self.location.get() {
                let dpi = GetDpiForWindow(bar).max(96);
                if let Some((lane, slots)) = crate::taskbar::lane(
                    l,
                    self.settings
                        .borrow()
                        .clocks
                        .iter()
                        .filter(|c| c.tray)
                        .count(),
                    dpi,
                    self.settings.borrow().taskbar_placement == settings::TaskbarPlacement::Hide,
                ) {
                    let clear = if l.vertical() {
                        lane.top > l.buttons_end && lane.bottom < l.tray.top
                    } else {
                        lane.left > l.buttons_end && lane.right < l.tray.left
                    };
                    report.push_str(&format!("taskbar visible slots: {slots}; avoids native tray and app buttons: {clear}\n"));
                }
                report.push_str(&format!(
                    "taskbar region: ({},{})-({},{}); tray starts at {}\n",
                    l.bar.left, l.bar.top, l.bar.right, l.bar.bottom, l.tray.left
                ));
            }
            report.push_str(&format!(
                "position stable after double-click lock: {stable}\n"
            ));
            let _ = std::fs::write("overlay-verification.log", report);
        }
    }

    unsafe fn clear_tray(&self) {
        unsafe {
            let ids = std::mem::take(&mut *self.tray_ids.borrow_mut());
            for id in ids {
                let data = NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.tray_hwnd.get(),
                    uID: id,
                    ..zeroed()
                };
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }

    unsafe fn update_tray(&self, rebuild: bool) {
        unsafe {
            if rebuild {
                self.clear_tray();
            }
            let utc = time::utc_now();
            let stamp = ((utc.wDay as i64 * 24 + utc.wHour as i64) * 60) + utc.wMinute as i64;
            if !rebuild && stamp == self.minute.get() {
                return;
            }
            self.minute.set(stamp);
            crate::render_diagnostic::count("data");
            if self.isolated {
                return;
            }
            let mut tooltip = format!(
                "{}\n{}",
                tr("Show desktop clocks"),
                time::date(&time::local_now())
            );
            let config = self.settings.borrow().clone();
            for c in config.clocks.iter().filter(|c| c.tray) {
                if let Some(t) = self
                    .zones
                    .iter()
                    .find(|z| z.key == c.zone)
                    .and_then(|z| time::convert(z, &utc))
                {
                    tooltip.push_str(&format!(
                        "\n{}  {}",
                        c.label,
                        time::clock(&t, config.twelve, false)
                    ));
                }
            }
            let mut data: NOTIFYICONDATAW = zeroed();
            data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.tray_hwnd.get();
            data.uID = 1;
            data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
            data.uCallbackMessage = TRAY_MSG;
            data.hIcon = self.small_icon;
            let tip = wide(&tooltip);
            let len = (tip.len() - 1).min(127);
            data.szTip[..len].copy_from_slice(&tip[..len]);
            let exists = self.tray_ids.borrow().contains(&1);
            let mut ok = Shell_NotifyIconW(if exists { NIM_MODIFY } else { NIM_ADD }, &data);
            if ok == 0 && exists {
                ok = Shell_NotifyIconW(NIM_ADD, &data);
            }
            if ok != 0 {
                if !exists {
                    self.tray_ids.borrow_mut().push(1);
                }
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            // small_icon is shared with the native windows and released at shutdown.
        }
    }

    /// Exercise the production tray callback on the isolated diagnostic window.
    /// No OS input is injected, and the isolated instance never saves settings.
    unsafe fn verify_tray_activation(&self) -> Vec<serde_json::Value> {
        assert!(self.isolated);
        unsafe {
            let saved = self.settings.borrow().clone();
            let hwnd = self.hwnd.get();
            let original_foreground = GetForegroundWindow();
            // An ordinary window above the clocks reproduces the real failure:
            // WS_VISIBLE alone does not establish that the user can see them.
            let cover = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("World Clock occlusion diagnostic"),
                WS_POPUP,
                -30000,
                -30000,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!cover.is_null());
            let above_cover = || {
                let mut window = GetWindow(cover, GW_HWNDPREV);
                while !window.is_null() {
                    if window == hwnd {
                        return true;
                    }
                    window = GetWindow(window, GW_HWNDPREV);
                }
                false
            };
            let mut checks = Vec::new();
            for (name, event) in [
                ("left_click_legacy", WM_LBUTTONUP as isize),
                ("left_click_v4", ((1 << 16) | WM_LBUTTONUP) as isize),
                ("mouse_activation_v4", ((1 << 16) | NIN_SELECT) as isize),
                (
                    "keyboard_activation_v4",
                    ((1 << 16) | NIN_KEYSELECT) as isize,
                ),
            ] {
                for has_clocks in [true, false] {
                    let states: &[&str] = if has_clocks {
                        &["hidden", "covered", "minimized"]
                    } else {
                        &["hidden"]
                    };
                    for &starting_state in states {
                        *self.settings.borrow_mut() = saved.clone();
                        if !has_clocks {
                            for clock in &mut self.settings.borrow_mut().clocks {
                                clock.desktop = false;
                            }
                        }
                        self.settings.borrow_mut().visible = starting_state != "hidden";
                        ShowWindow(
                            hwnd,
                            match starting_state {
                                "covered" => SW_SHOWNOACTIVATE,
                                "minimized" => SW_SHOWMINNOACTIVE,
                                _ => SW_HIDE,
                            },
                        );
                        self.sync_animation_timer();
                        SetWindowPos(
                            cover,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        SendMessageW(self.tray_hwnd.get(), TRAY_MSG, 1, event);
                        let first_visible = IsWindowVisible(hwnd) != 0;
                        let first_above_cover = above_cover();
                        let first_setting = self.settings.borrow().visible;
                        let click_through =
                            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0;
                        let topmost =
                            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
                        // Some shells deliver both a mouse-up and activation notification.
                        SendMessageW(self.tray_hwnd.get(), TRAY_MSG, 1, event);
                        let repeated_visible = IsWindowVisible(hwnd) != 0;
                        let passed = first_visible == has_clocks
                            && repeated_visible == has_clocks
                            && (!has_clocks || (first_above_cover && above_cover()))
                            && click_through
                            && !topmost
                            && !self.settings.borrow().topmost
                            && first_setting == has_clocks
                            && self.settings.borrow().visible == has_clocks
                            && IsIconic(hwnd) == 0
                            && self.editor_hwnd.get().is_null();
                        checks.push(serde_json::json!({
                            "event":name, "has_desktop_clocks":has_clocks,
                            "starting_state":starting_state,
                            "first_visible":first_visible, "repeated_visible":repeated_visible,
                            "above_ordinary_window":first_above_cover,
                            "click_through":click_through, "topmost":topmost,
                            "settings_open":!self.editor_hwnd.get().is_null(), "passed":passed
                        }));
                    }
                }
            }
            // Open and dismiss the actual native menu with an app-owned one-shot
            // timer. Its foreground owner must never raise/show the clock panel.
            thread_local! {
                static MENU_SHOWN: Cell<bool> = const { Cell::new(false) };
            }
            unsafe extern "system" fn dismiss_menu(hwnd: HWND, _: u32, id: usize, _: u32) {
                unsafe {
                    let mut info: GUITHREADINFO = zeroed();
                    info.cbSize = size_of::<GUITHREADINFO>() as u32;
                    if GetGUIThreadInfo(
                        windows_sys::Win32::System::Threading::GetCurrentThreadId(),
                        &mut info,
                    ) != 0
                    {
                        MENU_SHOWN.set(info.flags & GUI_INMENUMODE != 0);
                    }
                    KillTimer(hwnd, id);
                    EndMenu();
                }
            }
            for visible in [false, true] {
                MENU_SHOWN.set(false);
                *self.settings.borrow_mut() = saved.clone();
                self.settings.borrow_mut().visible = visible;
                self.position_desktop(false);
                SetWindowPos(
                    cover,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let timer = SetTimer(self.tray_hwnd.get(), 40, 50, Some(dismiss_menu));
                assert_ne!(timer, 0);
                SendMessageW(
                    self.tray_hwnd.get(),
                    TRAY_MSG,
                    0,
                    ((1 << 16) | WM_CONTEXTMENU) as isize,
                );
                KillTimer(self.tray_hwnd.get(), timer);
                let menu_preserved_clock = (IsWindowVisible(hwnd) != 0) == visible
                    && !above_cover()
                    && self.settings.borrow().visible == visible;
                checks.push(serde_json::json!({
                    "event":"right_click_menu_v4", "starting_state":if visible {"covered"} else {"hidden"},
                    "above_ordinary_window":above_cover(), "clock_visible":IsWindowVisible(hwnd) != 0,
                    "native_menu_shown":MENU_SHOWN.get(),
                    "menu_owner_is_clock":self.tray_hwnd.get() == hwnd,
                    "passed":MENU_SHOWN.get() && menu_preserved_clock && self.tray_hwnd.get() != hwnd && self.editor_hwnd.get().is_null()
                }));
            }
            DestroyWindow(cover);
            *self.settings.borrow_mut() = saved;
            self.position_desktop(false);
            if !original_foreground.is_null() {
                SetForegroundWindow(original_foreground);
            }
            checks
        }
    }

    unsafe fn show_desktop(&self, toggle: bool) {
        unsafe {
            let visible = !toggle || !self.settings.borrow().visible;
            self.settings.borrow_mut().visible = visible;
            if visible {
                self.position_desktop(false);
                ShowWindow(self.hwnd.get(), SW_SHOWNOACTIVATE);
            } else {
                ShowWindow(self.hwnd.get(), SW_HIDE);
            }
            self.sync_animation_timer();
            self.persist();
        }
    }

    unsafe fn reveal_desktop(&self) {
        if !self
            .settings
            .borrow()
            .clocks
            .iter()
            .any(|clock| clock.desktop)
        {
            return;
        }
        unsafe {
            self.show_desktop(false);
            SetForegroundWindow(self.hwnd.get());
            // Explicit user activation reveals the cards over ordinary windows
            // without changing the saved Always on top preference or input style.
            SetWindowPos(
                self.hwnd.get(),
                if self.moving.get() || self.settings.borrow().topmost {
                    HWND_TOPMOST
                } else {
                    HWND_TOP
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    unsafe fn menu(&self) {
        unsafe {
            let hwnd = self.tray_hwnd.get();
            let menu = CreatePopupMenu();
            let config = self.settings.borrow().clone();
            let utc = time::utc_now();
            for c in &config.clocks {
                if let Some(t) = self
                    .zones
                    .iter()
                    .find(|z| z.key == c.zone)
                    .and_then(|z| time::convert(z, &utc))
                {
                    let label = format!(
                        "{}    {} · {} · {}",
                        c.label.replace('&', "&&"),
                        time::clock(&t, config.twelve, false),
                        time::day_relation(&t, &time::local_now()),
                        time::offset(&t, &utc)
                    );
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&label).as_ptr());
                }
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                SHOW as usize,
                wide(tr(if config.visible {
                    "Hide desktop clocks"
                } else {
                    "Show desktop clocks"
                }))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                SETTINGS as usize,
                wide(tr("Settings…")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                UPDATES as usize,
                wide(tr("Updates…")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                MOVE as usize,
                wide(tr(if self.moving.get() {
                    "Lock desktop clocks"
                } else {
                    "Position desktop clocks…"
                }))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING | if config.topmost { MF_CHECKED } else { 0 },
                TOPMOST as usize,
                wide(tr("Always on top")).as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                QUIT as usize,
                wide(tr("Quit World Clock")).as_ptr(),
            );
            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(hwnd, WM_NULL, 0, 0);
            self.tray_command(command as u32);
        }
    }

    unsafe fn tray_command(&self, command: u32) {
        unsafe {
            match command {
                SHOW => self.show_desktop(true),
                SETTINGS => self.open_editor(),
                UPDATES => self.show_updates(),
                MOVE => self.move_desktop(),
                TOPMOST => {
                    let on = self.settings.borrow().topmost;
                    self.settings.borrow_mut().topmost = !on;
                    self.position_desktop(false);
                    self.persist();
                }
                QUIT => {
                    DestroyWindow(self.hwnd.get());
                }
                _ => {}
            }
        }
    }

    fn editor(&self) -> Option<Rc<Editor>> {
        self.editor.borrow().clone()
    }

    unsafe fn open_editor(&self) {
        if self.opening_editor.replace(true) {
            return;
        }
        unsafe {
            self.create_editor(true);
        }
        self.opening_editor.set(false);
    }

    unsafe fn create_editor(&self, visible: bool) {
        unsafe {
            if matches!(
                self.updates.borrow().state(),
                rust_auto_updator::State::Installing
            ) {
                return;
            }
            let existing = self.editor_hwnd.get();
            if !existing.is_null() {
                ShowWindow(existing, SW_RESTORE);
                SetForegroundWindow(existing);
                return;
            }
            let opening = window_geometry::SETTINGS.opening(self.hwnd.get(), self.profile.as_ref());
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT | WS_EX_APPWINDOW,
                EDIT_CLASS,
                wide(tr("World Clock — Settings")).as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
                opening.x(),
                opening.y(),
                1,
                1,
                self.hwnd.get(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                error(self.hwnd.get(), "Could not open Settings.");
                return;
            }
            window_geometry::SETTINGS.restore(hwnd, opening);
            self.editor_hwnd.set(hwnd);
            self.build_editor(hwnd);
            if visible {
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                if let Some(e) = self.editor() {
                    SetFocus(e.control(LIST));
                }
            }
        }
    }

    unsafe fn build_editor(&self, hwnd: HWND) {
        unsafe {
            let dpi = window_geometry::SETTINGS.layout(hwnd).dpi;
            let p = |v| ui::px(v, dpi);
            let font = ui::font(p(13), 400, "Segoe UI");
            let mut controls = Vec::new();
            let mut layout = Vec::new();
            let mut translations = Vec::new();
            let mut make = |class: &str,
                            title: &str,
                            id: i32,
                            x: i32,
                            y: i32,
                            width: i32,
                            height: i32,
                            style: u32,
                            ex: u32| {
                let (x, width) = match id {
                    TASKBAR_PLACEMENT | TASKBAR_BACKGROUND => (x, width),
                    id if id == TASKBAR_PLACEMENT + 100 => (x, width),
                    LIST | POSITION => (x, 278),
                    ADD => (24, 95),
                    REMOVE => (127, 95),
                    UP => (230, width),
                    DOWN => (270, width),
                    TWELVE => (24, 192),
                    SECONDS => (224, 192),
                    ONTOP => (424, 192),
                    STARTUP => (624, 192),
                    CANCEL | SAVE => (x + 130, width),
                    LANGUAGE | THEME | INTRO => (x, width),
                    id if id == LANGUAGE + 100 || id == THEME + 100 => (x, width),
                    _ => (
                        if x >= 278 { x + 50 } else { x },
                        if width >= 600 {
                            width + 130
                        } else if width >= 390 {
                            width + 80
                        } else {
                            width
                        },
                    ),
                };
                let y = if matches!(id, POSITION | UPDATE_SETTINGS | CANCEL | SAVE) {
                    y + 90
                } else {
                    y
                };
                let h = CreateWindowExW(
                    ex,
                    wide(class).as_ptr(),
                    wide(tr(title)).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    p(x),
                    p(y),
                    p(width),
                    p(height),
                    hwnd,
                    id as usize as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                SendMessageW(h, WM_SETFONT, font as usize, 1);
                if id != 0 {
                    controls.push((id, h));
                }
                layout.push((h, ui::rect(x, y, width, height)));
                if matches!(class, "STATIC" | "BUTTON") && !title.is_empty() {
                    translations.push((h, title.to_owned()));
                }
                h
            };
            let heading = make("STATIC", "Your clocks", 0, 24, 14, 400, 30, 0, 0);
            make(
                "STATIC",
                "Choose a time zone, give it a name, and pick where it appears.",
                0,
                24,
                47,
                665,
                22,
                0,
                0,
            );
            make("STATIC", "CLOCKS", 0, 24, 86, 190, 20, 0, 0);
            make(
                "LISTBOX",
                "",
                LIST,
                24,
                110,
                228,
                229,
                LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32 | WS_VSCROLL | WS_TABSTOP,
                WS_EX_CLIENTEDGE,
            );
            make("BUTTON", "+ Add", ADD, 24, 351, 70, 30, WS_TABSTOP, 0);
            make("BUTTON", "Remove", REMOVE, 102, 351, 70, 30, WS_TABSTOP, 0);
            make("BUTTON", "↑", UP, 180, 351, 32, 30, WS_TABSTOP, 0);
            make("BUTTON", "↓", DOWN, 220, 351, 32, 30, WS_TABSTOP, 0);
            make(
                "STATIC",
                "Search city, zone or UTC offset…",
                0,
                278,
                86,
                400,
                20,
                0,
                0,
            );
            let search = make(
                "EDIT",
                "",
                ZONE_SEARCH,
                278,
                110,
                310,
                28,
                ES_AUTOHSCROLL as u32 | WS_TABSTOP,
                WS_EX_CLIENTEDGE,
            );
            SendMessageW(search, EM_SETLIMITTEXT, 128, 0);
            SendMessageW(search, EM_SETCUEBANNER, 1, wide("").as_ptr() as isize);
            make(
                "BUTTON",
                "Clear",
                CLEAR_SEARCH,
                598,
                110,
                88,
                28,
                WS_TABSTOP,
                0,
            );
            make(
                "COMBOBOX",
                "",
                ZONE,
                278,
                146,
                408,
                310,
                CBS_DROPDOWNLIST as u32
                    | CBS_OWNERDRAWFIXED as u32
                    | CBS_HASSTRINGS as u32
                    | CBS_HASSTRINGS as u32
                    | WS_VSCROLL
                    | WS_TABSTOP,
                0,
            );
            make("STATIC", "DISPLAY NAME", 0, 278, 188, 390, 20, 0, 0);
            let label = make(
                "EDIT",
                "",
                LABEL,
                278,
                212,
                408,
                30,
                ES_AUTOHSCROLL as u32 | WS_TABSTOP,
                WS_EX_CLIENTEDGE,
            );
            SendMessageW(label, EM_SETLIMITTEXT, 36, 0);
            make("STATIC", "SHOW THIS CLOCK", 0, 278, 254, 390, 20, 0, 0);
            make(
                "BUTTON",
                "On desktop",
                DESKTOP,
                278,
                278,
                190,
                27,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "In taskbar",
                TRAY,
                478,
                278,
                208,
                27,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "STATIC",
                "Taskbar clocks sit beside the tray.\r\nDesktop cards pass all mouse input through.",
                0,
                278,
                315,
                408,
                48,
                0,
                0,
            );
            make("STATIC", "", 0, 24, 399, 662, 1, 0x10, 0);
            make(
                "BUTTON",
                "Updates…",
                UPDATE_SETTINGS,
                278,
                482,
                122,
                32,
                WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "12-hour time",
                TWELVE,
                24,
                412,
                155,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "Show seconds",
                SECONDS,
                195,
                412,
                155,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "Always on top",
                ONTOP,
                366,
                412,
                155,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "Start with Windows",
                STARTUP,
                537,
                412,
                157,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "Save && position clocks…",
                POSITION,
                24,
                482,
                228,
                32,
                WS_TABSTOP,
                0,
            );
            make(
                "BUTTON",
                "Appearance…",
                APPEARANCE,
                278,
                358,
                208,
                30,
                WS_TABSTOP,
                0,
            );
            make("BUTTON", "Cancel", CANCEL, 486, 482, 94, 32, WS_TABSTOP, 0);
            make(
                "BUTTON",
                "Save",
                SAVE,
                592,
                482,
                94,
                32,
                BS_DEFPUSHBUTTON as u32 | WS_TABSTOP,
                0,
            );
            // Interface preferences save immediately and preserve any unsaved clock edits.
            make("STATIC", "Language", LANGUAGE + 100, 24, 450, 96, 22, 0, 0);
            let language = make(
                "COMBOBOX",
                "",
                LANGUAGE,
                128,
                445,
                220,
                220,
                CBS_DROPDOWNLIST as u32
                    | CBS_OWNERDRAWFIXED as u32
                    | CBS_HASSTRINGS as u32
                    | WS_TABSTOP,
                0,
            );
            for value in LANGUAGES {
                SendMessageW(
                    language,
                    CB_ADDSTRING,
                    0,
                    wide(value.native_name()).as_ptr() as isize,
                );
            }
            make("STATIC", "Theme", THEME + 100, 380, 450, 96, 22, 0, 0);
            let theme = make(
                "COMBOBOX",
                "",
                THEME,
                484,
                445,
                140,
                120,
                CBS_DROPDOWNLIST as u32
                    | CBS_OWNERDRAWFIXED as u32
                    | CBS_HASSTRINGS as u32
                    | WS_TABSTOP,
                0,
            );
            for value in ["Light", "Dark"] {
                SendMessageW(theme, CB_ADDSTRING, 0, wide(tr(value)).as_ptr() as isize);
            }
            make(
                "BUTTON",
                "Show intro on launch",
                INTRO,
                644,
                447,
                172,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make("STATIC", "TASKBAR CLOCKS", 0, 24, 482, 600, 20, 0, 0);
            make(
                "STATIC",
                "Placement",
                TASKBAR_PLACEMENT + 100,
                24,
                508,
                96,
                22,
                0,
                0,
            );
            let placement = make(
                "COMBOBOX",
                "",
                TASKBAR_PLACEMENT,
                128,
                503,
                280,
                160,
                CBS_DROPDOWNLIST as u32
                    | CBS_OWNERDRAWFIXED as u32
                    | CBS_HASSTRINGS as u32
                    | WS_TABSTOP,
                0,
            );
            for mode in settings::TaskbarPlacement::ALL {
                SendMessageW(
                    placement,
                    CB_ADDSTRING,
                    0,
                    wide(tr(mode.label())).as_ptr() as isize,
                );
            }
            SendMessageW(
                placement,
                CB_SETCURSEL,
                self.settings.borrow().taskbar_placement as usize,
                0,
            );
            make(
                "BUTTON",
                "Shade background behind text",
                TASKBAR_BACKGROUND,
                424,
                508,
                392,
                26,
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                0,
            );
            make(
                "STATIC",
                "Choose how clocks share taskbar space with app buttons.",
                TASKBAR_HINT,
                24,
                538,
                665,
                22,
                0,
                0,
            );
            SendMessageW(
                language,
                CB_SETCURSEL,
                self.settings.borrow().language as usize,
                0,
            );
            SendMessageW(
                theme,
                CB_SETCURSEL,
                self.settings.borrow().theme as usize,
                0,
            );
            let heading_font = ui::font(p(22), 600, "Segoe UI");
            SendMessageW(heading, WM_SETFONT, heading_font as usize, 1);
            let e = Rc::new(Editor {
                draft: RefCell::new(self.settings.borrow().clone()),
                selected: Cell::new(0),
                loading: Cell::new(true),
                font: Cell::new(font),
                font_dpi: Cell::new(dpi),
                heading_font: Cell::new(heading_font),
                heading,
                controls,
                layout,
                translations,
                startup: !self.isolated && settings::startup_enabled(),
            });
            let s = e.draft.borrow();
            for (id, checked) in [
                (TWELVE, s.twelve),
                (SECONDS, s.seconds),
                (ONTOP, s.topmost),
                (STARTUP, e.startup),
                (TASKBAR_BACKGROUND, s.taskbar_text_background),
                (INTRO, s.show_intro),
            ] {
                SendMessageW(
                    e.control(id),
                    BM_SETCHECK,
                    if checked { BST_CHECKED } else { BST_UNCHECKED } as usize,
                    0,
                );
            }
            drop(s);
            *self.editor.borrow_mut() = Some(e.clone());
            self.reservation_hint.borrow_mut().clear();
            self.update_reservation_hint();
            self.refresh_list(&e);
            self.select_clock(&e, 0);
            e.loading.set(false);
            self.layout_editor(hwnd);
            theme::apply_window(hwnd);
        }
    }

    unsafe fn layout_editor(&self, hwnd: HWND) {
        unsafe {
            let Some(editor) = self.editor() else { return };
            let layout = window_geometry::SETTINGS.layout(hwnd);
            let save = editor.control(SAVE);
            let cancel = editor.control(CANCEL);
            let list = editor.control(LIST);
            let font_changed = layout.dpi != editor.font_dpi.replace(layout.dpi);
            let font = if font_changed {
                ui::font(ui::px(13, layout.dpi), 400, "Segoe UI")
            } else {
                editor.font.get()
            };
            for &(control, bounds) in &editor.layout {
                let horizontal = if control == save || control == cancel {
                    Anchor::End
                } else if bounds.left >= 328 && bounds.right >= 800 {
                    Anchor::Stretch
                } else {
                    Anchor::Start
                };
                let vertical = if control == list {
                    Anchor::Stretch
                } else if bounds.top >= 345 {
                    Anchor::End
                } else {
                    Anchor::Start
                };
                let bounds = layout.place(bounds, horizontal, vertical);
                window_geometry::move_control(control, bounds);
                if font_changed {
                    SendMessageW(control, WM_SETFONT, font as usize, 1);
                }
            }
            if font_changed {
                let heading = ui::font(ui::px(22, layout.dpi), 600, "Segoe UI");
                SendMessageW(editor.heading, WM_SETFONT, heading as usize, 1);
                DeleteObject(editor.heading_font.replace(heading));
                DeleteObject(editor.font.replace(font));
            }
        }
    }

    unsafe fn refresh_interface(&self, e: &Editor) {
        unsafe {
            let was_loading = e.loading.replace(true);
            SetWindowTextW(
                self.editor_hwnd.get(),
                wide(tr("World Clock — Settings")).as_ptr(),
            );
            for (control, key) in &e.translations {
                SetWindowTextW(*control, wide(tr(key)).as_ptr());
            }
            self.reservation_hint.borrow_mut().clear();
            self.update_reservation_hint();
            SendMessageW(
                e.control(ZONE_SEARCH),
                EM_SETCUEBANNER,
                1,
                wide("").as_ptr() as isize,
            );
            let theme = e.control(THEME);
            SendMessageW(theme, CB_RESETCONTENT, 0, 0);
            for name in ["Light", "Dark"] {
                SendMessageW(theme, CB_ADDSTRING, 0, wide(tr(name)).as_ptr() as isize);
            }
            SendMessageW(
                theme,
                CB_SETCURSEL,
                self.settings.borrow().theme as usize,
                0,
            );
            let placement = e.control(TASKBAR_PLACEMENT);
            let selected = SendMessageW(placement, CB_GETCURSEL, 0, 0);
            SendMessageW(placement, CB_RESETCONTENT, 0, 0);
            for mode in settings::TaskbarPlacement::ALL {
                SendMessageW(
                    placement,
                    CB_ADDSTRING,
                    0,
                    wide(tr(mode.label())).as_ptr() as isize,
                );
            }
            SendMessageW(placement, CB_SETCURSEL, selected as usize, 0);
            self.filter_zones(e);
            e.loading.set(was_loading);
            theme::apply_window(self.editor_hwnd.get());
            self.refresh_update_interface();
            ui::invalidate_caches();
            self.desktop_refresh.invalidate();
            self.paint_desktop(true);
            self.update_tray(true);
            self.update_taskbar(true);
        }
    }

    unsafe fn refresh_list(&self, e: &Editor) {
        unsafe {
            let was = e.loading.replace(true);
            let list = e.control(LIST);
            SendMessageW(list, WM_SETREDRAW, 0, 0);
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
            for c in &e.draft.borrow().clocks {
                SendMessageW(list, LB_ADDSTRING, 0, wide(&c.label).as_ptr() as isize);
            }
            SendMessageW(list, LB_SETCURSEL, e.selected.get(), 0);
            SendMessageW(list, WM_SETREDRAW, 1, 0);
            InvalidateRect(list, null(), 1);
            e.loading.set(was);
            let len = e.draft.borrow().clocks.len();
            EnableWindow(
                e.control(REMOVE),
                e.draft.borrow().can_remove_clock(e.selected.get()) as i32,
            );
            EnableWindow(e.control(ADD), (len < MAX_CLOCKS) as i32);
            EnableWindow(e.control(UP), (e.selected.get() > 0) as i32);
            EnableWindow(e.control(DOWN), (e.selected.get() + 1 < len) as i32);
        }
    }

    unsafe fn select_clock(&self, e: &Editor, index: usize) {
        unsafe {
            let c = e.draft.borrow().clocks.get(index).cloned();
            let Some(c) = c else { return };
            let was = e.loading.replace(true);
            e.selected.set(index);
            SetWindowTextW(e.control(LABEL), wide(&c.label).as_ptr());
            SetWindowTextW(e.control(ZONE_SEARCH), w!(""));
            self.filter_zones(e);
            for (id, checked) in [(DESKTOP, c.desktop), (TRAY, c.tray)] {
                SendMessageW(
                    e.control(id),
                    BM_SETCHECK,
                    if checked { BST_CHECKED } else { BST_UNCHECKED } as usize,
                    0,
                );
            }
            self.refresh_list(e);
            e.loading.set(was);
        }
    }

    unsafe fn filter_zones(&self, e: &Editor) {
        unsafe {
            let was = e.loading.replace(true);
            let mut query = [0u16; 129];
            GetWindowTextW(
                e.control(ZONE_SEARCH),
                query.as_mut_ptr(),
                query.len() as i32,
            );
            let query = time::unw(&query);
            let current = e.draft.borrow().clocks[e.selected.get()].zone.clone();
            populate_zone_choices(e.control(ZONE), &self.zones, &query, &current);
            EnableWindow(e.control(CLEAR_SEARCH), !query.is_empty() as i32);
            e.loading.set(was);
        }
    }

    unsafe fn editor_command(&self, id: i32, notification: u32) {
        unsafe {
            let Some(e) = self.editor() else { return };
            if e.loading.get() {
                return;
            }
            let hwnd = self.editor_hwnd.get();
            let index = e.selected.get();
            match id {
                LANGUAGE | THEME if notification == CBN_SELCHANGE => {
                    let language = SendMessageW(e.control(LANGUAGE), CB_GETCURSEL, 0, 0);
                    let theme = SendMessageW(e.control(THEME), CB_GETCURSEL, 0, 0);
                    if let Some(language) = LANGUAGES.get(language as usize).copied() {
                        let mut config = self.settings.borrow().clone();
                        config.language = language;
                        config.theme = if theme == 1 {
                            Theme::Dark
                        } else {
                            Theme::Light
                        };
                        if let Err(message) = self.save_config(&config) {
                            let saved = self.settings.borrow();
                            SendMessageW(
                                e.control(LANGUAGE),
                                CB_SETCURSEL,
                                saved.language as usize,
                                0,
                            );
                            SendMessageW(e.control(THEME), CB_SETCURSEL, saved.theme as usize, 0);
                            drop(saved);
                            error(hwnd, &message);
                            return;
                        }
                        i18n::set_language(language);
                        theme::set_theme(config.theme);
                        e.draft.borrow_mut().language = config.language;
                        e.draft.borrow_mut().theme = config.theme;
                        *self.settings.borrow_mut() = config;
                        self.refresh_interface(&e);
                    }
                }
                INTRO if notification == BN_CLICKED => {
                    let enabled =
                        SendMessageW(e.control(INTRO), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    let mut config = self.settings.borrow().clone();
                    config.show_intro = enabled;
                    if let Err(message) = self.save_config(&config) {
                        SendMessageW(
                            e.control(INTRO),
                            BM_SETCHECK,
                            if enabled { BST_UNCHECKED } else { BST_CHECKED } as usize,
                            0,
                        );
                        error(hwnd, &message);
                        return;
                    }
                    e.draft.borrow_mut().show_intro = enabled;
                    *self.settings.borrow_mut() = config;
                }
                UPDATE_SETTINGS => self.show_updates(),
                LIST if notification == LBN_SELCHANGE => {
                    let selected = SendMessageW(e.control(LIST), LB_GETCURSEL, 0, 0);
                    if selected >= 0 {
                        self.select_clock(&e, selected as usize);
                    }
                }
                LABEL if notification == EN_CHANGE => {
                    let mut buf = [0u16; 128];
                    GetWindowTextW(e.control(LABEL), buf.as_mut_ptr(), buf.len() as i32);
                    if let Some(c) = e.draft.borrow_mut().clocks.get_mut(index) {
                        c.label = time::unw(&buf);
                    }
                    self.refresh_list(&e);
                }
                ZONE_SEARCH if notification == EN_CHANGE => self.filter_zones(&e),
                CLEAR_SEARCH => {
                    SetFocus(e.control(ZONE_SEARCH));
                    SetWindowTextW(e.control(ZONE_SEARCH), w!(""));
                }
                ZONE if notification == CBN_SELCHANGE => {
                    if let Some(z) =
                        selected_zone_index(e.control(ZONE)).and_then(|index| self.zones.get(index))
                    {
                        e.draft.borrow_mut().clocks[index].zone = z.key.clone();
                    }
                    self.refresh_list(&e);
                }
                DESKTOP | TRAY => {
                    let checked =
                        SendMessageW(e.control(id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    let mut s = e.draft.borrow_mut();
                    let c = &mut s.clocks[index];
                    if id == DESKTOP {
                        c.desktop = checked;
                    } else {
                        c.tray = checked;
                    }
                }
                ADD => {
                    if e.draft.borrow().clocks.len() >= MAX_CLOCKS {
                        return;
                    }
                    e.draft.borrow_mut().clocks.push(Clock {
                        zone: self
                            .zones
                            .iter()
                            .find(|z| z.key == "UTC")
                            .or_else(|| self.zones.iter().find(|z| z.key != "@local"))
                            .map_or_else(|| "@local".into(), |z| z.key.clone()),
                        label: tr("New clock").into(),
                        desktop: true,
                        tray: false,
                        style: CardStyle::default(),
                    });
                    let index = e.draft.borrow().clocks.len() - 1;
                    self.select_clock(&e, index);
                    SetFocus(e.control(LABEL));
                    SendMessageW(e.control(LABEL), EM_SETSEL, 0, -1);
                }
                REMOVE => {
                    if !e.draft.borrow_mut().remove_clock(index) {
                        return;
                    }
                    self.select_clock(&e, index.min(e.draft.borrow().clocks.len() - 1));
                }
                UP | DOWN => {
                    let len = e.draft.borrow().clocks.len();
                    let other = if id == UP {
                        index.saturating_sub(1)
                    } else {
                        (index + 1).min(len - 1)
                    };
                    e.draft.borrow_mut().clocks.swap(index, other);
                    self.select_clock(&e, other);
                }
                SAVE | IDOK => {
                    let mut draft = e.draft.borrow().clone();
                    {
                        let current = self.settings.borrow();
                        // The tray can move or reveal clocks while Settings has a draft open.
                        (draft.x, draft.y, draft.visible) = (current.x, current.y, current.visible);
                    }
                    for (i, c) in draft.clocks.iter_mut().enumerate() {
                        c.label = c.label.trim().to_owned();
                        if c.label.is_empty() || !c.has_valid_destination() {
                            self.select_clock(&e, i);
                            MessageBoxW(
                                hwnd,
                                wide(tr(if c.label.is_empty() {
                                    "Give this clock a display name."
                                } else {
                                    "Choose Desktop, Taskbar, or both for this clock."
                                }))
                                .as_ptr(),
                                w!("World Clock"),
                                MB_OK | MB_ICONINFORMATION,
                            );
                            SetFocus(e.control(if c.label.is_empty() { LABEL } else { DESKTOP }));
                            return;
                        }
                    }
                    let check =
                        |id| SendMessageW(e.control(id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    draft.twelve = check(TWELVE);
                    draft.seconds = check(SECONDS);
                    draft.topmost = check(ONTOP);
                    let selected = SendMessageW(e.control(TASKBAR_PLACEMENT), CB_GETCURSEL, 0, 0);
                    draft.taskbar_placement = settings::TaskbarPlacement::ALL
                        .get(selected as usize)
                        .copied()
                        .unwrap_or_default();
                    draft.taskbar_text_background = check(TASKBAR_BACKGROUND);
                    let startup = check(STARTUP);
                    if !self.isolated
                        && startup != e.startup
                        && let Err(err) = settings::set_startup(startup)
                    {
                        error(hwnd, &err);
                        return;
                    }
                    if let Err(err) = self.save_config(&draft) {
                        if !self.isolated && startup != e.startup {
                            let _ = settings::set_startup(e.startup);
                        }
                        error(hwnd, &err);
                        return;
                    }
                    *self.settings.borrow_mut() = draft;
                    self.position_desktop(false);
                    self.update_tray(true);
                    self.update_taskbar(true);
                    DestroyWindow(hwnd);
                }
                APPEARANCE => {
                    let clock = e.draft.borrow().clocks[index].clone();
                    let zone = self
                        .zones
                        .iter()
                        .find(|z| z.key == clock.zone)
                        .unwrap_or(&self.zones[0]);
                    let twelve =
                        SendMessageW(e.control(TWELVE), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    let seconds =
                        SendMessageW(e.control(SECONDS), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    if let Some((style, all)) =
                        appearance::edit(hwnd, &clock, zone, twelve, seconds, self.profile.clone())
                    {
                        let mut draft = e.draft.borrow_mut();
                        if all {
                            for c in &mut draft.clocks {
                                c.style = style.clone();
                            }
                        } else {
                            draft.clocks[index].style = style;
                        }
                    }
                }
                POSITION => {
                    self.editor_command(SAVE, 0);
                    if self.editor_hwnd.get().is_null() && !self.moving.get() {
                        self.move_desktop();
                    }
                }
                CANCEL | IDCANCEL => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
        }
    }
}

unsafe extern "system" fn desktop_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let a = app();
        if msg == a.taskbar_created && msg != 0 {
            a.tray_ids.borrow_mut().clear();
            a.update_tray(true);
            a.location.set(None);
            return 0;
        }
        match msg {
            WM_PAINT => {
                crate::render_diagnostic::count("paint");
                let mut ps = zeroed();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                // The layered window retains its complete frame across expose events.
                0
            }
            WM_ERASEBKGND => 1,
            WM_TIMER if wparam == 2 => {
                a.paint_desktop(false);
                0
            }
            WM_TIMER if wparam == 3 => {
                a.update_taskbar(false);
                0
            }
            WM_TIMER if wparam == intro_window::FRAME_TIMER => {
                a.intro_frame();
                0
            }
            WM_TIMER if wparam == intro_window::PREVIEW_TIMER => {
                DestroyWindow(hwnd);
                0
            }
            WM_TIMER => {
                a.poll_updates();
                let reservation_changed = a.reservation.borrow_mut().poll();
                if reservation_changed {
                    a.update_reservation_hint();
                }
                let tick = a.ticks.get().wrapping_add(1);
                a.ticks.set(tick);
                if a.taskbar_diagnostic && (tick == 1 || tick == 2) {
                    a.settings.borrow_mut().taskbar_text_background = tick == 2;
                }
                let previous = a.minute.get();
                a.update_tray(false);
                let changed = previous != a.minute.get();
                a.paint_desktop(false);
                if !a.taskbar_diagnostic {
                    desktop::keep_above_desktop(hwnd);
                }
                a.update_taskbar(changed || reservation_changed);
                let previous_phase = a
                    .diagnostic
                    .borrow()
                    .as_ref()
                    .map(|diagnostic| diagnostic.phase());
                let done = a
                    .diagnostic
                    .borrow_mut()
                    .as_mut()
                    .map(|diagnostic| diagnostic.tick(hwnd));
                if done == Some(true) {
                    DestroyWindow(hwnd);
                    return 0;
                }
                let phase = a
                    .diagnostic
                    .borrow()
                    .as_ref()
                    .map(|diagnostic| diagnostic.phase());
                if phase != previous_phase {
                    if phase == Some(1) {
                        a.show_desktop(true);
                    }
                    if phase == Some(3) {
                        a.show_desktop(false);
                    }
                }
                if tick == 8 && std::env::args().any(|s| s == "--verify-overlays") {
                    a.verify_overlays();
                }
                0
            }
            WM_TIMECHANGE | WM_SETTINGCHANGE | WM_FONTCHANGE | WM_THEMECHANGED => {
                if msg == WM_SETTINGCHANGE {
                    render::refresh_motion_preference();
                }
                ui::invalidate_caches();
                a.minute.set(-1);
                a.update_tray(false);
                a.position_desktop(false);
                a.update_taskbar(true);
                0
            }
            WM_DPICHANGED => {
                if !a.hwnd.get().is_null() {
                    let r = &*(lparam as *const RECT);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    a.position_desktop(false);
                }
                0
            }
            WM_DISPLAYCHANGE => {
                a.position_desktop(false);
                a.update_taskbar(true);
                0
            }
            WM_EXITSIZEMOVE => {
                if a.moving.get() {
                    a.remember_desktop_position();
                }
                0
            }
            WM_NCLBUTTONDBLCLK | WM_LBUTTONDBLCLK if a.moving.get() => {
                a.move_desktop();
                0
            }
            WM_NCHITTEST => {
                if a.moving.get() {
                    HTCAPTION as isize
                } else {
                    HTTRANSPARENT as isize
                }
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            instance::REOPEN => {
                if !a.accepts_relaunch.get()
                    || a.opening_editor.get()
                    || !a.updates.try_borrow().is_ok_and(|updates| {
                        !matches!(updates.state(), rust_auto_updator::State::Installing)
                    })
                {
                    return instance::RETRY;
                }
                a.finish_intro();
                a.open_editor();
                0
            }
            updates::WAKE => {
                a.poll_updates();
                0
            }
            WM_CLOSE => {
                if a.moving.get() {
                    a.move_desktop();
                }
                0
            }
            WM_QUERYENDSESSION => {
                a.persist();
                1
            }
            WM_DESTROY => {
                a.accepts_relaunch.set(false);
                a.close_intro();
                let updates = a.update_window.hwnd.get();
                if !updates.is_null() {
                    DestroyWindow(updates);
                }
                let e = a.editor_hwnd.get();
                if !e.is_null() {
                    DestroyWindow(e);
                }
                let bar = a.bar_hwnd.get();
                if !bar.is_null() && bar != hwnd {
                    DestroyWindow(bar);
                }
                a.clear_tray();
                let tray = a.tray_hwnd.replace(null_mut());
                if !tray.is_null() {
                    DestroyWindow(tray);
                }
                KillTimer(hwnd, 1);
                KillTimer(hwnd, 2);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == TRAY_MSG {
            let a = app();
            let event = lparam as u32 & 0xffff;
            if matches!(
                event,
                WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK | WM_CONTEXTMENU
            ) {
                // Using the tray during the launch intro shows the clocks at once.
                a.finish_intro();
            }
            match event {
                WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => a.reveal_desktop(),
                NIN_BALLOONUSERCLICK => a.open_editor(),
                WM_CONTEXTMENU => a.menu(),
                _ => {}
            }
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn taskbar_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                // UpdateLayeredWindow retains the last complete frame across activation.
                let mut ps = zeroed();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_NCHITTEST => HTTRANSPARENT as isize,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_DESTROY => {
                // Explorer destroys owned popups along with a recreated taskbar.
                // The next update creates and attaches a fresh overlay.
                let a = app();
                if a.bar_hwnd.get() == hwnd {
                    a.bar_hwnd.set(null_mut());
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn editor_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MEASUREITEM => {
                (*(lparam as *mut MEASUREITEMSTRUCT)).itemHeight =
                    ui::px(22, GetDpiForWindow(hwnd).max(96)) as u32;
                1
            }
            WM_DRAWITEM => {
                i32::from(theme::draw_combo(&*(lparam as *const DRAWITEMSTRUCT))) as isize
            }
            WM_ERASEBKGND => theme::erase(hwnd, wparam as HDC),
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                theme::control_color(msg, wparam as HDC) as isize
            }
            WM_COMMAND => {
                app().editor_command((wparam & 0xffff) as i32, ((wparam >> 16) & 0xffff) as u32);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DPICHANGED => {
                window_geometry::SETTINGS.fit_window(hwnd, Some(*(lparam as *const RECT)));
                app().layout_editor(hwnd);
                0
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                window_geometry::SETTINGS.fit_window(hwnd, None);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_GETMINMAXINFO => {
                window_geometry::SETTINGS.min_track_size(hwnd, &mut *(lparam as *mut MINMAXINFO));
                0
            }
            WM_SIZE if wparam != SIZE_MINIMIZED as usize => {
                app().layout_editor(hwnd);
                0
            }
            WM_EXITSIZEMOVE => {
                window_geometry::SETTINGS.remember(hwnd, app().profile.as_ref());
                0
            }
            WM_DESTROY => {
                let a = app();
                window_geometry::SETTINGS.remember(hwnd, a.profile.as_ref());
                a.editor_hwnd.set(null_mut());
                let e = a.editor.borrow_mut().take();
                if let Some(e) = e {
                    DeleteObject(e.font.get());
                    DeleteObject(e.heading_font.get());
                }
                a.paint_desktop(true);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_zone_picker_preserves_identity_and_requires_an_explicit_choice() {
        unsafe {
            struct TestWindow(HWND);
            impl Drop for TestWindow {
                fn drop(&mut self) {
                    unsafe { DestroyWindow(self.0) };
                }
            }
            let parent = TestWindow(CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                400,
                200,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!parent.0.is_null());
            let combo = CreateWindowExW(
                0,
                w!("COMBOBOX"),
                null(),
                WS_CHILD
                    | CBS_DROPDOWNLIST as u32
                    | CBS_OWNERDRAWFIXED as u32
                    | CBS_HASSTRINGS as u32
                    | CBS_HASSTRINGS as u32,
                0,
                0,
                400,
                200,
                parent.0,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!combo.is_null());
            let zones: Vec<_> = [
                ("@local", "Local"),
                ("GMT Standard Time", "London"),
                ("Tokyo Standard Time", "Tokyo"),
            ]
            .into_iter()
            .map(|(key, display)| Zone {
                key: key.into(),
                display: display.into(),
                info: None,
            })
            .collect();
            populate_zone_choices(combo, &zones, "", "GMT Standard Time");
            assert_eq!(SendMessageW(combo, CB_GETCOUNT, 0, 0), 3);
            assert_eq!(selected_zone_index(combo), Some(1));

            populate_zone_choices(combo, &zones, "tokyo", "GMT Standard Time");
            assert_eq!(SendMessageW(combo, CB_GETCOUNT, 0, 0), 2);
            assert_eq!(selected_zone_index(combo), None);
            SendMessageW(combo, CB_SETCURSEL, 1, 0);
            assert_eq!(selected_zone_index(combo), Some(2));

            populate_zone_choices(combo, &zones, "no such zone", "Tokyo Standard Time");
            assert_eq!(IsWindowEnabled(combo), 0);
            assert_eq!(selected_zone_index(combo), None);

            populate_zone_choices(combo, &zones, "", "Tokyo Standard Time");
            assert_ne!(IsWindowEnabled(combo), 0);
            assert_eq!(selected_zone_index(combo), Some(2));
            populate_zone_choices(combo, &zones, "tokyo", "Tokyo Standard Time");
            assert_eq!(SendMessageW(combo, CB_GETCOUNT, 0, 0), 1);
            assert_eq!(selected_zone_index(combo), Some(2));
        }
    }
}
