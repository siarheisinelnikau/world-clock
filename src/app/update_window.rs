//! Presents update status and controls using the shared update engine.

use super::{App, SAVE, app, error};
use crate::{
    i18n::tr,
    theme,
    time::wide,
    ui, updates,
    window_geometry::{self, Anchor},
};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{DeleteObject, HDC, HFONT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*, Input::KeyboardAndMouse::EnableWindow, Shell::*, WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

pub(super) const CLASS: PCWSTR = w!("WorldClock.Updates.v1");
const CHECK: i32 = 100;
const INSTALL: i32 = 101;
const CHECK_ON_STARTUP: i32 = 102;
const STATUS: i32 = 110;
const CONTROLS: [(&str, &str, i32, [i32; 4], u32); 5] = [
    ("STATIC", "", STATUS, [24, 20, 672, 186], 0),
    (
        "BUTTON",
        "Check for updates on startup",
        CHECK_ON_STARTUP,
        [24, 216, 672, 28],
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
    ),
    (
        "BUTTON",
        "Check for updates",
        CHECK,
        [24, 272, 250, 34],
        WS_TABSTOP,
    ),
    (
        "BUTTON",
        "Download and install",
        INSTALL,
        [286, 272, 284, 34],
        WS_TABSTOP,
    ),
    ("BUTTON", "Close", IDCLOSE, [582, 272, 114, 34], WS_TABSTOP),
];

#[derive(Default)]
pub(super) struct View {
    pub(super) hwnd: Cell<HWND>,
    font: Cell<HFONT>,
    font_dpi: Cell<u32>,
    status: RefCell<String>,
    buttons: Cell<(bool, bool)>,
    announced: Cell<bool>,
}

impl App {
    unsafe fn layout_updates(&self, hwnd: HWND) {
        unsafe {
            if self.update_window.hwnd.get() != hwnd {
                return;
            }
            let layout = window_geometry::UPDATES.layout(hwnd);
            let font_changed = layout.dpi != self.update_window.font_dpi.replace(layout.dpi);
            let font = if font_changed {
                ui::font(ui::px(13, layout.dpi), 400, "Segoe UI")
            } else {
                self.update_window.font.get()
            };
            for (_, _, id, [x, y, width, height], _) in CONTROLS {
                let horizontal = match id {
                    STATUS | CHECK_ON_STARTUP => Anchor::Stretch,
                    IDCLOSE => Anchor::End,
                    _ => Anchor::Start,
                };
                let vertical = if id == STATUS {
                    Anchor::Stretch
                } else {
                    Anchor::End
                };
                let control = GetDlgItem(hwnd, id);
                let bounds = layout.place(ui::rect(x, y, width, height), horizontal, vertical);
                window_geometry::move_control(control, bounds);
                if font_changed {
                    SendMessageW(control, WM_SETFONT, font as usize, 1);
                }
            }
            if font_changed {
                DeleteObject(self.update_window.font.replace(font));
            }
        }
    }

    pub(super) unsafe fn show_updates(&self) {
        unsafe {
            if !self.update_window.hwnd.get().is_null() {
                ShowWindow(self.update_window.hwnd.get(), SW_RESTORE);
                SetForegroundWindow(self.update_window.hwnd.get());
                return;
            }
            let owner = self.editor_hwnd.get();
            let anchor = if owner.is_null() {
                self.hwnd.get()
            } else {
                owner
            };
            let opening = window_geometry::UPDATES.opening(anchor, self.profile.as_ref());
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                CLASS,
                wide(tr("World Clock — Updates")).as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
                opening.x(),
                opening.y(),
                1,
                1,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                error(self.hwnd.get(), "Could not open the Updates dialog.");
                return;
            }
            window_geometry::UPDATES.restore(hwnd, opening);
            self.update_window.hwnd.set(hwnd);
            for (class, text, id, _, style) in CONTROLS {
                CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    wide(tr(text)).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    id as usize as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
            }
            self.layout_updates(hwnd);
            SendMessageW(
                GetDlgItem(hwnd, 102),
                BM_SETCHECK,
                if self.settings.borrow().check_updates_on_startup {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                } as usize,
                0,
            );
            self.update_window.status.borrow_mut().clear();
            self.update_window.buttons.set((true, true));
            theme::apply_window(hwnd);
            self.poll_updates();
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
    }

    pub(super) unsafe fn poll_updates(&self) {
        unsafe {
            let enabled = self.settings.borrow().check_updates_on_startup;
            let result = self.updates.borrow_mut().poll(enabled);
            if result.ready_to_install {
                if !self.editor_hwnd.get().is_null() {
                    self.editor_command(SAVE, 0);
                    if !self.editor_hwnd.get().is_null() {
                        self.updates.borrow_mut().installation_failed(
                            "Save or correct the current clock settings before installing.".into(),
                        );
                        return;
                    }
                }
                let install = self.save_config(&self.settings.borrow()).and_then(|()| {
                    let mut prepared = self
                        .updates
                        .borrow_mut()
                        .take_prepared()
                        .ok_or("Update preparation was lost.")?;
                    rust_auto_updator::handoff(&mut prepared)
                });
                match install {
                    Ok(()) => {
                        let dialog = self.update_window.hwnd.get();
                        if !dialog.is_null() {
                            DestroyWindow(dialog);
                        }
                        DestroyWindow(self.hwnd.get());
                        return;
                    }
                    Err(error) => self.updates.borrow_mut().installation_failed(error),
                }
            }
            let controller = self.updates.borrow();
            if controller.update_available() && !self.update_window.announced.replace(true) {
                let mut data: NOTIFYICONDATAW = zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = self.tray_hwnd.get();
                data.uID = 1;
                data.uFlags = NIF_INFO;
                data.dwInfoFlags = NIIF_INFO;
                for (target, text) in [
                    (&mut data.szInfoTitle[..], "World Clock update available"),
                    (
                        &mut data.szInfo[..],
                        "Open Updates from Settings or the tray menu to download and install.",
                    ),
                ] {
                    let text = wide(tr(text));
                    let count = (text.len() - 1).min(target.len() - 1);
                    target[..count].copy_from_slice(&text[..count]);
                }
                Shell_NotifyIconW(NIM_MODIFY, &data);
            }
            let dialog = self.update_window.hwnd.get();
            if !dialog.is_null() {
                let status = updates::status(&controller);
                if status != *self.update_window.status.borrow() {
                    SetWindowTextW(GetDlgItem(dialog, 110), wide(&status).as_ptr());
                    *self.update_window.status.borrow_mut() = status;
                }
                let buttons = (
                    controller.enabled() && !controller.state().busy(),
                    controller.update_available(),
                );
                if self.update_window.buttons.replace(buttons) != buttons {
                    EnableWindow(GetDlgItem(dialog, 100), i32::from(buttons.0));
                    EnableWindow(GetDlgItem(dialog, 101), i32::from(buttons.1));
                }
            }
        }
    }

    pub(super) unsafe fn refresh_update_interface(&self) {
        unsafe {
            let updates = self.update_window.hwnd.get();
            if !updates.is_null() {
                SetWindowTextW(updates, wide(tr("World Clock — Updates")).as_ptr());
                for (id, text) in [
                    (100, "Check for updates"),
                    (101, "Download and install"),
                    (102, "Check for updates on startup"),
                    (IDCLOSE, "Close"),
                ] {
                    SetWindowTextW(GetDlgItem(updates, id), wide(tr(text)).as_ptr());
                }
                theme::apply_window(updates);
                self.update_window.status.borrow_mut().clear();
                self.poll_updates();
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
    unsafe {
        match msg {
            WM_ERASEBKGND => theme::erase(hwnd, wparam as HDC),
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                theme::control_color(msg, wparam as HDC) as isize
            }
            WM_COMMAND => {
                let a = app();
                match (wparam & 0xffff) as i32 {
                    100 => {
                        a.updates.borrow_mut().check();
                        a.poll_updates();
                    }
                    101 => {
                        a.updates.borrow_mut().download_available();
                        a.poll_updates();
                    }
                    102 => {
                        let enabled = SendMessageW(GetDlgItem(hwnd, 102), BM_GETCHECK, 0, 0)
                            == BST_CHECKED as isize;
                        let mut config = a.settings.borrow().clone();
                        config.check_updates_on_startup = enabled;
                        match a.save_config(&config) {
                            Ok(()) => {
                                *a.settings.borrow_mut() = config;
                                if let Some(editor) = a.editor() {
                                    editor.draft.borrow_mut().check_updates_on_startup = enabled;
                                }
                            }
                            Err(message) => {
                                error(hwnd, &message);
                                SendMessageW(
                                    GetDlgItem(hwnd, 102),
                                    BM_SETCHECK,
                                    if !enabled { BST_CHECKED } else { BST_UNCHECKED } as usize,
                                    0,
                                );
                            }
                        }
                    }
                    IDCLOSE | IDCANCEL => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DPICHANGED => {
                window_geometry::UPDATES.fit_window(hwnd, Some(*(lparam as *const RECT)));
                app().layout_updates(hwnd);
                0
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                window_geometry::UPDATES.fit_window(hwnd, None);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_GETMINMAXINFO => {
                window_geometry::UPDATES.min_track_size(hwnd, &mut *(lparam as *mut MINMAXINFO));
                0
            }
            WM_SIZE if wparam != SIZE_MINIMIZED as usize => {
                app().layout_updates(hwnd);
                0
            }
            WM_EXITSIZEMOVE => {
                window_geometry::UPDATES.remember(hwnd, app().profile.as_ref());
                0
            }
            WM_DESTROY => {
                let a = app();
                window_geometry::UPDATES.remember(hwnd, a.profile.as_ref());
                a.update_window.hwnd.set(null_mut());
                a.update_window.font_dpi.set(0);
                DeleteObject(a.update_window.font.replace(null_mut()));
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
