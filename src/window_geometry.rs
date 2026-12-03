//! Normal window placement in screen coordinates, adjusted to the destination DPI.

use crate::{settings::Profile, ui};
use serde::{Deserialize, Serialize};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromRect, MonitorFromWindow,
    },
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

pub const SETTINGS: Dialog = Dialog::new("SettingsWindow", 840, 624);
pub const UPDATES: Dialog = Dialog::new("UpdatesWindow", 720, 330);
pub const APPEARANCE: Dialog = Dialog::new("AppearanceWindow", 840, 582);

#[derive(Clone, Copy)]
pub struct Dialog {
    key: &'static str,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
}

impl Placement {
    fn valid(self) -> bool {
        (1..=16_384).contains(&self.width)
            && (1..=16_384).contains(&self.height)
            && (48..=960).contains(&self.dpi)
            && (-1_000_000..=1_000_000).contains(&self.x)
            && (-1_000_000..=1_000_000).contains(&self.y)
    }
}

pub struct Opening {
    work: RECT,
    saved: Option<Placement>,
}

impl Opening {
    pub fn x(&self) -> i32 {
        self.work.left + 1
    }

    pub fn y(&self) -> i32 {
        self.work.top + 1
    }
}

#[derive(Clone, Copy)]
pub enum Anchor {
    Start,
    End,
    Stretch,
}

pub struct Layout {
    pub dpi: u32,
    extra_x: i32,
    extra_y: i32,
}

impl Layout {
    pub fn place(&self, rect: RECT, horizontal: Anchor, vertical: Anchor) -> RECT {
        use Anchor::{End, Start, Stretch};
        let axis = |start, end, extra, anchor| {
            let start = ui::px(start, self.dpi);
            let length = ui::px(end, self.dpi) - start;
            match anchor {
                Start => (start, length),
                End => (start + extra, length),
                Stretch => (start, length + extra),
            }
        };
        let (x, width) = axis(rect.left, rect.right, self.extra_x, horizontal);
        let (y, height) = axis(rect.top, rect.bottom, self.extra_y, vertical);
        ui::rect(x, y, width, height)
    }
}

impl Dialog {
    const fn new(key: &'static str, width: i32, height: i32) -> Self {
        Self { key, width, height }
    }

    fn load(self, profile: &Profile) -> Option<Placement> {
        let placement = serde_json::from_str::<Placement>(&profile.read(self.key)?).ok()?;
        placement.valid().then_some(placement)
    }

    /// Resolve the target before creating the hidden HWND so its DPI comes from that display.
    pub unsafe fn opening(self, owner: HWND, profile: Option<&Profile>) -> Opening {
        let saved = profile.and_then(|profile| self.load(profile));
        // SAFETY: The caller provides a live UI-thread window or a null owner.
        let work = unsafe {
            let monitor = if let Some(position) = saved {
                let area = ui::rect(position.x, position.y, position.width, position.height);
                MonitorFromRect(&area, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST)
            };
            work_area(monitor)
        };
        Opening { work, saved }
    }

    /// Set normal geometry before building controls or showing the window.
    pub unsafe fn restore(self, hwnd: HWND, opening: Opening) {
        // SAFETY: The caller owns a valid HWND created on the target monitor.
        unsafe {
            let dpi = window_dpi(hwnd);
            let min = self.minimum(hwnd, dpi);
            let proposed = opening.saved.map_or_else(
                || {
                    ui::rect(
                        opening.work.left + (width(opening.work) - min.0) / 2,
                        opening.work.top + (height(opening.work) - min.1) / 2,
                        min.0,
                        min.1,
                    )
                },
                |saved| {
                    ui::rect(
                        saved.x,
                        saved.y,
                        scale_size(saved.width, saved.dpi, dpi),
                        scale_size(saved.height, saved.dpi, dpi),
                    )
                },
            );
            set_bounds(hwnd, fit(proposed, opening.work, min));
        }
    }

    pub unsafe fn remember(self, hwnd: HWND, profile: Option<&Profile>) {
        let Some(profile) = profile else { return };
        // SAFETY: Called by the owner thread before the window handle is destroyed.
        unsafe {
            if IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
                return;
            }
            let mut bounds = RECT::default();
            if GetWindowRect(hwnd, &mut bounds) == 0
                || MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL).is_null()
            {
                return;
            }
            let placement = Placement {
                x: bounds.left,
                y: bounds.top,
                width: width(bounds),
                height: height(bounds),
                dpi: window_dpi(hwnd),
            };
            if placement.valid()
                && let Ok(value) = serde_json::to_string(&placement)
                && profile.read(self.key).as_deref() != Some(&value)
                && let Err(error) = profile.write(self.key, &value)
            {
                eprintln!("{error}");
            }
        }
    }

    pub fn preference_key(self) -> &'static str {
        self.key
    }

    pub unsafe fn min_track_size(self, hwnd: HWND, limits: &mut MINMAXINFO) {
        // SAFETY: Used by the owner thread with WM_GETMINMAXINFO's live structure.
        unsafe {
            let min = self.minimum(hwnd, window_dpi(hwnd));
            let work = work_area(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
            limits.ptMinTrackSize.x = min.0.min(width(work));
            limits.ptMinTrackSize.y = min.1.min(height(work));
        }
    }

    pub unsafe fn fit_window(self, hwnd: HWND, suggested: Option<RECT>) {
        // SAFETY: The caller provides a live HWND on its owner thread.
        unsafe {
            if IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
                return;
            }
            let mut bounds = RECT::default();
            if GetWindowRect(hwnd, &mut bounds) == 0 {
                return;
            }
            let proposed = suggested.unwrap_or(bounds);
            let area = work_area(MonitorFromRect(&proposed, MONITOR_DEFAULTTONEAREST));
            let fitted = fit(proposed, area, self.minimum(hwnd, window_dpi(hwnd)));
            if [fitted.left, fitted.top, fitted.right, fitted.bottom]
                != [bounds.left, bounds.top, bounds.right, bounds.bottom]
            {
                set_bounds(hwnd, fitted);
            }
        }
    }

    pub unsafe fn layout(self, hwnd: HWND) -> Layout {
        // SAFETY: The caller provides a live HWND, queried without mutating its state.
        unsafe {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            let width = width(client).max(1);
            let height = height(client).max(1);
            let dpi = window_dpi(hwnd)
                .min(((width * 96 / self.width).min(height * 96 / self.height)).max(1) as u32);
            Layout {
                dpi,
                extra_x: width - ui::px(self.width, dpi),
                extra_y: height - ui::px(self.height, dpi),
            }
        }
    }

    unsafe fn minimum(self, hwnd: HWND, dpi: u32) -> (i32, i32) {
        // SAFETY: The caller provides a live HWND; Windows fills the local rectangle.
        unsafe {
            let mut bounds = ui::rect(0, 0, ui::px(self.width, dpi), ui::px(self.height, dpi));
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            AdjustWindowRectExForDpi(&mut bounds, style, 0, extended, dpi);
            (width(bounds), height(bounds))
        }
    }
}

unsafe fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: The caller supplies the handle; fall back before Windows assigns a monitor.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 96 } else { dpi }
}

pub unsafe fn work_area(monitor: HMONITOR) -> RECT {
    let mut information = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The output structures are valid and sized for the queried Win32 functions.
    unsafe {
        if !monitor.is_null() && GetMonitorInfoW(monitor, &mut information) != 0 {
            return information.rcWork;
        }
        let mut fallback = RECT::default();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut fallback as *mut RECT).cast(), 0) != 0 {
            return fallback;
        }
        ui::rect(
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN).max(1),
            GetSystemMetrics(SM_CYSCREEN).max(1),
        )
    }
}

pub fn fit(proposed: RECT, work: RECT, minimum: (i32, i32)) -> RECT {
    let work_width = width(work).max(1);
    let work_height = height(work).max(1);
    let width = width(proposed).clamp(minimum.0.clamp(1, work_width), work_width);
    let height = height(proposed).clamp(minimum.1.clamp(1, work_height), work_height);
    ui::rect(
        proposed
            .left
            .clamp(work.left, (work.right - width).max(work.left)),
        proposed
            .top
            .clamp(work.top, (work.bottom - height).max(work.top)),
        width,
        height,
    )
}

fn width(rect: RECT) -> i32 {
    rect.right.saturating_sub(rect.left)
}

fn height(rect: RECT) -> i32 {
    rect.bottom.saturating_sub(rect.top)
}

fn scale_size(pixels: i32, from_dpi: u32, to_dpi: u32) -> i32 {
    let from = i64::from(from_dpi);
    ((i64::from(pixels) * i64::from(to_dpi) + from / 2) / from) as i32
}

unsafe fn set_bounds(hwnd: HWND, rect: RECT) {
    // SAFETY: The caller owns the live HWND and supplies physical screen coordinates.
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            rect.left,
            rect.top,
            width(rect),
            height(rect),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub unsafe fn move_control(hwnd: HWND, rect: RECT) {
    // SAFETY: The caller owns the child control and provides client coordinates.
    unsafe { set_bounds(hwnd, rect) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_keep_title_and_content_in_work_area() {
        let left_monitor = ui::rect(-1920, -180, 1920, 1040);
        let existing = fit(ui::rect(-1730, -100, 1050, 810), left_monitor, (840, 624));
        assert_eq!(
            (
                existing.left,
                existing.top,
                width(existing),
                height(existing)
            ),
            (-1730, -100, 1050, 810)
        );

        let smaller_work = ui::rect(55, 24, 740, 520);
        let refitted = fit(existing, smaller_work, (840, 624));
        assert_eq!(
            (
                refitted.left,
                refitted.top,
                width(refitted),
                height(refitted)
            ),
            (55, 24, 740, 520)
        );

        let taskbar_reserved = ui::rect(76, 0, 1524, 850);
        let oversized = fit(ui::rect(1400, 700, 950, 720), taskbar_reserved, (840, 624));
        assert_eq!((oversized.right, oversized.bottom), (1600, 850));
    }

    #[test]
    fn placement_preserves_exact_pixels_on_the_same_display_and_scales_for_a_new_dpi() {
        assert_eq!(scale_size(1003, 120, 120), 1003);
        assert_eq!(scale_size(1003, 120, 144), 1204);
        assert_eq!(scale_size(1003, 120, 96), 802);
    }
}
