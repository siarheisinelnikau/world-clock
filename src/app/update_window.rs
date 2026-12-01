//! Presents update status and controls using the shared update engine.

use super::{App, SAVE, app, error};
use crate::{i18n::tr, theme, time::wide, ui, updates};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject, HDC},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*, HiDpi::*, Input::KeyboardAndMouse::EnableWindow, Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

pub(super) const CLASS: PCWSTR = w!("WorldClock.Updates.v1");

#[derive(Default)]
pub(super) struct View {
    pub(super) hwnd: Cell<HWND>,
    status: RefCell<String>,
    buttons: Cell<(bool, bool)>,
    announced: Cell<bool>,
}

impl App {
    pub(super) unsafe fn show_updates(&self) {
        unsafe {
            if !self.update_window.hwnd.get().is_null() {
                ShowWindow(self.update_window.hwnd.get(), SW_RESTORE);
                SetForegroundWindow(self.update_window.hwnd.get());
                return;
            }
            let dpi = GetDpiForWindow(self.hwnd.get()).max(96);
            let p = |value| ui::px(value, dpi);
            let mut bounds = ui::rect(0, 0, p(720), p(330));
            let flags = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
            AdjustWindowRectExForDpi(&mut bounds, flags, 0, 0, dpi);
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                CLASS,
                wide(tr("World Clock — Updates")).as_ptr(),
                flags,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                self.editor_hwnd.get(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                error(self.hwnd.get(), "Could not open the Updates dialog.");
                return;
            }
            self.update_window.hwnd.set(hwnd);
            let controls = [
                ("STATIC", "", 110, 24, 20, 672, 186, 0),
                (
                    "BUTTON",
                    "Check for updates on startup",
                    102,
                    24,
                    216,
                    672,
                    28,
                    BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                ),
                (
                    "BUTTON",
                    "Check for updates",
                    100,
                    24,
                    272,
                    250,
                    34,
                    WS_TABSTOP,
                ),
                (
                    "BUTTON",
                    "Download and install",
                    101,
                    286,
                    272,
                    284,
                    34,
                    WS_TABSTOP,
                ),
                ("BUTTON", "Close", IDCLOSE, 582, 272, 114, 34, WS_TABSTOP),
            ];
            for (class, text, id, x, y, width, height, style) in controls {
                let control = CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    wide(tr(text)).as_ptr(),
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
                SendMessageW(
                    control,
                    WM_SETFONT,
                    GetStockObject(DEFAULT_GUI_FONT) as usize,
                    1,
                );
            }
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
                let install = self.settings.borrow().save().and_then(|()| {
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
                        match config.save() {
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
            WM_DESTROY => {
                app().update_window.hwnd.set(null_mut());
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
