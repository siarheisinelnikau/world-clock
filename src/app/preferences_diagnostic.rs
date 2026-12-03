//! Finite native preference round trip against a dedicated registry test profile.

use super::{App, SAVE, SETTINGS, THEME, TRAY_MSG, UPDATES};
use crate::{
    appearance,
    settings::Profile,
    theme::{self, Theme},
    ui,
    window_geometry::{self, Dialog},
};
use serde_json::{Value, json};
use std::{path::PathBuf, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Save,
    Restore,
    Recover,
}

pub(super) struct Probe {
    pub(super) profile: Profile,
    phase: Phase,
    output: PathBuf,
}

impl Probe {
    pub(super) fn from_args() -> Result<Option<Self>, String> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args
            .first()
            .is_none_or(|arg| arg != "--diagnose-preferences")
        {
            return Ok(None);
        }
        let [_, output, profile, phase] = args.as_slice() else {
            return Err("Usage: --diagnose-preferences <absolute-output.json> <numeric-profile-id> <save|restore|recover>".into());
        };
        let output = PathBuf::from(output);
        if !output.is_absolute() {
            return Err("Use an absolute diagnostic output path.".into());
        }
        let profile = profile
            .to_str()
            .and_then(Profile::diagnostic)
            .ok_or("Expected a numeric diagnostic profile ID.")?;
        let phase = match phase.to_str() {
            Some("save") => Phase::Save,
            Some("restore") => Phase::Restore,
            Some("recover") => Phase::Recover,
            _ => return Err("Unknown preference diagnostic phase.".into()),
        };
        Ok(Some(Self {
            profile,
            phase,
            output,
        }))
    }

    pub(super) unsafe fn verify(self, app: &App) -> Result<(), String> {
        // SAFETY: All HWNDs and messages are confined to this app's diagnostic UI thread.
        unsafe {
            let saving = self.phase == Phase::Save;
            let expected = if self.phase == Phase::Restore {
                Theme::Light
            } else {
                Theme::Dark
            };
            if saving && self.profile.read("Config").is_some() {
                return Err("Use a fresh diagnostic profile for the save phase.".into());
            }
            if theme::current() != expected {
                return Err(format!(
                    "Expected {expected:?} on startup, saw {:?}.",
                    theme::current()
                ));
            }
            let desktop = app.hwnd.get();
            if self.phase == Phase::Recover {
                for dialog in [
                    window_geometry::SETTINGS,
                    window_geometry::UPDATES,
                    window_geometry::APPEARANCE,
                ] {
                    self.profile.write(
                        dialog.preference_key(),
                        r#"{"x":-190000,"y":-150000,"width":1500,"height":1200,"dpi":96}"#,
                    )?;
                }
                {
                    let mut config = app.settings.borrow_mut();
                    config.x = -190_000;
                    config.y = -150_000;
                }
                app.position_desktop(true);
            }
            let desktop_before = bounds(desktop)?;
            let old_desktop_position = {
                let config = app.settings.borrow();
                [config.x, config.y]
            };
            if self.phase == Phase::Restore && desktop_before[..2] != old_desktop_position {
                return Err("Desktop clocks lost their independent position.".into());
            }
            ShowWindow(desktop, SW_HIDE);
            SendMessageW(app.tray_hwnd.get(), TRAY_MSG, 0, WM_LBUTTONUP as isize);
            if IsWindowVisible(desktop) == 0 || !inside_work_area(desktop)? {
                return Err("Tray activation did not reveal the clocks in the work area.".into());
            }

            app.tray_command(SETTINGS);
            let settings = app.editor_hwnd.get();
            let editor = app
                .editor()
                .ok_or("Tray Settings command did not open the editor.")?;
            let theme_selector = editor.control(THEME);
            if SendMessageW(theme_selector, CB_GETCURSEL, 0, 0) != expected as isize {
                return Err("The theme selector disagrees with the saved theme.".into());
            }
            let selected = match self.phase {
                Phase::Save => Theme::Light,
                Phase::Restore => Theme::Dark,
                Phase::Recover => expected,
            };
            if selected != expected {
                SendMessageW(theme_selector, CB_SETCURSEL, selected as usize, 0);
                SendMessageW(
                    settings,
                    WM_COMMAND,
                    THEME as usize | ((CBN_SELCHANGE as usize) << 16),
                    theme_selector as isize,
                );
                if theme::current() != selected || self.profile.load().theme != selected {
                    return Err(
                        "The native Theme control did not apply and save the selected value."
                            .into(),
                    );
                }
            }

            let settings_bounds = self.window(window_geometry::SETTINGS, settings, 31)?;
            app.tray_command(UPDATES);
            let updates = app.update_window.hwnd.get();
            let updates_bounds = self.window(window_geometry::UPDATES, updates, 68)?;
            DestroyWindow(updates);

            let clock = &app.settings.borrow().clocks[0].clone();
            let zone = app
                .zones
                .iter()
                .find(|zone| clock.zone == zone.key)
                .ok_or("Missing fixture zone.")?;
            let mut appearance_bounds = Err("Appearance did not open.".into());
            appearance::edit_with(
                settings,
                clock,
                zone,
                false,
                false,
                Some(self.profile.clone()),
                |hwnd| {
                    appearance_bounds = self.window(window_geometry::APPEARANCE, hwnd, 96);
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                },
            );
            let appearance_bounds = appearance_bounds?;

            if saving {
                app.move_desktop();
                let work = window_geometry::work_area(MonitorFromWindow(
                    desktop,
                    MONITOR_DEFAULTTONEAREST,
                ));
                SetWindowPos(
                    desktop,
                    null_mut(),
                    work.left + 75,
                    work.top + 85,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE,
                );
                app.move_desktop();
                let moved = bounds(desktop)?;
                let saved = self
                    .profile
                    .read(window_geometry::SETTINGS.preference_key());
                ShowWindow(settings, SW_MINIMIZE);
                SendMessageW(settings, WM_EXITSIZEMOVE, 0, 0);
                DestroyWindow(settings);
                if saved.is_none()
                    || saved
                        != self
                            .profile
                            .read(window_geometry::SETTINGS.preference_key())
                {
                    return Err("Minimizing Settings replaced its normal geometry.".into());
                }
                app.tray_command(SETTINGS);
                app.editor_command(SAVE, 0);
                let config = self.profile.load();
                if [config.x, config.y] != moved[..2] {
                    return Err(
                        "Saving a Settings draft replaced the clocks' newer position.".into(),
                    );
                }
            } else {
                DestroyWindow(settings);
            }

            let report = json!({
                "pid": std::process::id(),
                "initial_theme": expected,
                "saved_theme": selected,
                "settings": settings_bounds,
                "updates": updates_bounds,
                "appearance": appearance_bounds,
                "desktop_clocks": bounds(desktop)?,
                "tray_routes": ["show clocks", "Settings", "Updates"],
                "offscreen_fixture": self.phase == Phase::Recover,
                "minimized_placement_preserved": saving,
            });
            std::fs::write(
                self.output,
                serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?,
            )
            .map_err(|error| error.to_string())
        }
    }

    unsafe fn window(&self, dialog: Dialog, hwnd: HWND, offset: i32) -> Result<[i32; 4], String> {
        // SAFETY: The caller provides one of the diagnostic's live, app-owned dialogs.
        unsafe {
            let initial = bounds(hwnd)?;
            if self.phase == Phase::Save {
                let work =
                    window_geometry::work_area(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
                let desired = ui::rect(
                    work.left + offset,
                    work.top + offset,
                    initial[2] - initial[0] + 105,
                    initial[3] - initial[1] + 55,
                );
                let fitted = window_geometry::fit(desired, work, (1, 1));
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    fitted.left,
                    fitted.top,
                    fitted.right - fitted.left,
                    fitted.bottom - fitted.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                SendMessageW(hwnd, WM_EXITSIZEMOVE, 0, 0);
            }
            let actual = bounds(hwnd)?;
            if !inside_work_area(hwnd)? {
                return Err(format!(
                    "{} is outside the working area.",
                    dialog.preference_key()
                ));
            }
            if self.phase != Phase::Recover {
                let saved = self
                    .profile
                    .read(dialog.preference_key())
                    .ok_or("Missing saved dialog placement.")?;
                let saved: Value =
                    serde_json::from_str(&saved).map_err(|error| error.to_string())?;
                let expected = [
                    actual[0],
                    actual[1],
                    actual[2] - actual[0],
                    actual[3] - actual[1],
                    GetDpiForWindow(hwnd) as i32,
                ];
                for (key, value) in ["x", "y", "width", "height", "dpi"]
                    .into_iter()
                    .zip(expected)
                {
                    if saved[key].as_i64() != Some(value.into()) {
                        return Err(format!(
                            "{} differs from the saved {key}: {value} vs {}.",
                            dialog.preference_key(),
                            saved[key]
                        ));
                    }
                }
            }
            Ok(actual)
        }
    }
}

unsafe fn bounds(hwnd: HWND) -> Result<[i32; 4], String> {
    let mut bounds = RECT::default();
    // SAFETY: The caller uses only diagnostic window handles from the same UI thread.
    if hwnd.is_null() || unsafe { GetWindowRect(hwnd, &mut bounds) } == 0 {
        return Err("The diagnostic could not read the app window bounds.".into());
    }
    Ok([bounds.left, bounds.top, bounds.right, bounds.bottom])
}

unsafe fn inside_work_area(hwnd: HWND) -> Result<bool, String> {
    // SAFETY: The caller supplies one of this process's diagnostic windows.
    unsafe {
        let [left, top, right, bottom] = bounds(hwnd)?;
        let work = window_geometry::work_area(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
        Ok(left >= work.left && top >= work.top && right <= work.right && bottom <= work.bottom)
    }
}
