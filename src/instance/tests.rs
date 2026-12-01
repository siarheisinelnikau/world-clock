use super::*;
use crate::time::wide;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::null_mut,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const ROOT: &str = "WORLD_CLOCK_INSTANCE_TEST_ROOT";
const ACTOR: &str = "WORLD_CLOCK_INSTANCE_TEST_ACTOR";
static ACTIVATIONS: AtomicUsize = AtomicUsize::new(0);

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ready() {
        assert!(Instant::now() < deadline, "instance test timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn mark(root: &Path, name: &str) {
    fs::write(root.join(name), []).unwrap();
}

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Actor(Child);

impl Actor {
    fn start(root: &Path, id: &str) -> Self {
        Self(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "instance::tests::actor"])
                .env(ROOT, root)
                .env(ACTOR, id)
                .spawn()
                .unwrap(),
        )
    }

    fn finish(&mut self) {
        until(|| {
            self.0.try_wait().unwrap().is_some_and(|status| {
                assert!(status.success(), "instance actor exited with {status}");
                true
            })
        });
    }
}

impl Drop for Actor {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn relaunches_during_startup_and_shutdown_preserve_one_primary() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let root = TestDir(std::env::temp_dir().join(format!(
        "world-clock-instance-{}-{}",
        std::process::id(),
        nonce.as_nanos()
    )));
    let path = &root.0;
    fs::create_dir(path).unwrap();
    let mut first = Actor::start(path, "first");
    let mut second = Actor::start(path, "second");
    until(|| path.join("first-waiting").is_file() && path.join("second-waiting").is_file());
    mark(path, "launch");
    until(|| path.join("first-primary").is_file() || path.join("second-primary").is_file());
    until(|| path.join("first-attempt").is_file() && path.join("second-attempt").is_file());
    thread::sleep(Duration::from_millis(120));
    mark(path, "show");
    let (primary_id, primary, secondary) = if path.join("first-primary").is_file() {
        ("first", &mut first, &mut second)
    } else {
        ("second", &mut second, &mut first)
    };
    secondary.finish();
    assert_ne!(
        path.join("first-primary").is_file(),
        path.join("second-primary").is_file()
    );
    until(|| path.join(format!("{primary_id}-activated-1")).is_file());

    Actor::start(path, "running").finish();
    assert!(path.join("running-forwarded").is_file());
    until(|| path.join(format!("{primary_id}-activated-2")).is_file());

    mark(path, &format!("{primary_id}-close"));
    until(|| path.join(format!("{primary_id}-closing")).is_file());
    let mut replacement = Actor::start(path, "replacement");
    until(|| path.join("replacement-attempt").is_file());
    thread::sleep(Duration::from_millis(120));
    mark(path, &format!("{primary_id}-exit"));
    primary.finish();
    until(|| path.join("replacement-primary").is_file());
    assert!(!path.join("replacement-forwarded").exists());
    until(|| path.join("replacement-ready").is_file());
    replacement.0.kill().unwrap();
    assert!(!replacement.0.wait().unwrap().success());

    let mut final_actor = Actor::start(path, "final");
    until(|| path.join("final-ready").is_file());
    assert!(path.join("final-primary").is_file());
    mark(path, "final-close");
    mark(path, "final-exit");
    final_actor.finish();
}

unsafe extern "system" fn activation_window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == REOPEN {
        ACTIVATIONS.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    // SAFETY: Delegate all unhandled messages with their original arguments.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[test]
fn actor() {
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    let id = std::env::var(ACTOR).unwrap();
    let name = root.file_name().unwrap().to_str().unwrap();
    let mutex = wide(&format!("Local\\{name}"));
    let class = wide(name);
    let mark_actor = |action: &str| mark(&root, &format!("{id}-{action}"));
    let has = |action| root.join(format!("{id}-{action}")).is_file();
    mark_actor("waiting");
    until(|| root.join("launch").is_file());
    mark_actor("attempt");
    let Some(_primary) = acquire_named(mutex.as_ptr(), class.as_ptr()).unwrap() else {
        mark_actor("forwarded");
        return;
    };
    mark_actor("primary");
    until(|| root.join("show").is_file());

    // SAFETY: This process owns the hidden fixture window and pumps it on this thread.
    unsafe {
        let module = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpszClassName: class.as_ptr(),
            hInstance: module,
            lpfnWndProc: Some(activation_window),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        assert!(!window.is_null());
        mark_actor("ready");
        let mut last_count = 0;
        until(|| {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            let count = ACTIVATIONS.load(Ordering::Relaxed);
            if count != last_count {
                last_count = count;
                mark_actor(&format!("activated-{count}"));
            }
            has("close")
        });
        assert_ne!(DestroyWindow(window), 0);
    }
    mark_actor("closing");
    until(|| has("exit"));
}
