//! Android: the app is a NativeActivity (no Java of its own); `android/` builds this library
//! as `libfcop_android.so`, whose `android_main` calls `main` here.
//!
//! The player's files go into the app's external storage
//! (`Android/data/<package>/files/game_files`, reachable from a computer over USB): a CD image
//! put there is unpacked by `setup` as on the desktop. stdout and stderr go to logcat (tag
//! "fcop") and to `fcop.log` beside `game_files`; `fcop.env` there sets FCOP_ switches.

use crate::setup;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{FromRawFd, RawFd};
use winit::platform::android::activity::AndroidApp;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

/// `f` with the activity (`FcopActivity`, android/java) through JNI, on this thread.
fn with_activity<T>(f: impl FnOnce(&mut jni::Env, &jni::objects::JObject) -> jni::errors::Result<T>) -> Option<T> {
    let app = crate::platform::window::ANDROID_APP.get()?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr() as jni::sys::jobject;
    vm.attach_current_thread(|env| {
        // (not ours to delete: android-activity's global reference)
        let obj = unsafe { jni::objects::JObject::from_raw(env, activity) };
        f(env, &obj)
    })
    .map_err(|e: jni::errors::Error| eprintln!("warn: JNI: {e}"))
    .ok()
}

/// Open the system's file picker for a CD image (its answer: `picked`).
pub fn pick_image() -> bool {
    with_activity(|env, a| env.call_method(a, jni::jni_str!("pickImage"), jni::jni_sig!("()V"), &[]).map(|_| ())).is_some()
}

/// The phone's vibration: `strength` 1...255 for `ms` milliseconds, 0 stops it.
pub fn vibrate(ms: i32, strength: i32) {
    use jni::objects::JValue;
    with_activity(|env, a| {
        env.call_method(a, jni::jni_str!("vibrate"), jni::jni_sig!("(II)V"), &[JValue::Int(ms), JValue::Int(strength)]).map(|_| ())
    });
}

/// The picker's answer: None while it is open, Some(None) when the player cancelled, else the
/// chosen file (open for reading).
pub fn picked() -> Option<Option<std::fs::File>> {
    let fd = with_activity(|env, a| {
        let class = env.get_object_class(a)?;
        env.get_static_field(&class, jni::jni_str!("picked"), jni::jni_sig!("I"))?.i()
    })?;
    match fd {
        -2 => None,
        fd if fd >= 0 => Some(Some(unsafe { std::fs::File::from_raw_fd(fd) })),
        _ => Some(None),
    }
}

/// Android's INFO priority.
const INFO: i32 = 4;

/// stdout and stderr into a pipe; its lines to logcat and to `fcop.log` in `dir`.
fn output(dir: &std::path::Path) {
    let mut fds: [RawFd; 2] = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    unsafe {
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
    }
    let mut log = std::fs::File::create(dir.join("fcop.log")).ok();
    let read = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    std::thread::spawn(move || {
        for line in BufReader::new(read).split(b'\n').map_while(Result::ok) {
            if let Some(f) = log.as_mut() {
                let _ = f.write_all(&line);
                let _ = f.write_all(b"\n");
            }
            let mut text = line;
            text.retain(|&b| b != 0);
            text.push(0);
            unsafe { __android_log_write(INFO, c"fcop".as_ptr(), text.as_ptr().cast()) };
        }
    });
}

/// The stack of threads Rust starts without a size of their own, android_main's among them:
/// guest calls nest on the host stack like the original's. Set by `set_stack` when the library
/// is loaded, before android-activity starts that thread (only reserved, not used, memory).
pub const STACK: &str = "268435456";

/// Called from the library's initialiser (`android/src/lib.rs`).
pub fn set_stack() {
    if std::env::var_os("RUST_MIN_STACK").is_none() {
        // (when the library is loaded: no thread of ours runs yet)
        unsafe { std::env::set_var("RUST_MIN_STACK", STACK) };
    }
}

/// `fcop.env` beside `game_files`: the switches a desktop gets as environment variables
/// (`FCOP_...=value`, a line each, `#` comments), as an app cannot be started with any.
fn env_file(path: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some((k, v)) = line.split_once('=') {
            // (no other thread of ours runs yet)
            unsafe { std::env::set_var(k.trim(), v.trim()) };
        }
    }
}

/// The app's start (`android_main`, on a thread of its own the activity started).
pub fn main(app: AndroidApp) {
    // Android made the activity anew in this process while the game runs on the old one (the
    // game cannot move over): end the process, Android starts the app afresh
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        eprintln!("the activity was made anew: starting again");
        unsafe { libc::_exit(0) };
    }
    let dir = app.external_data_path().or_else(|| app.internal_data_path()).expect("no folder for the app's files");
    env_file(&dir.join("fcop.env"));
    // made by the app: a folder made by someone else (adb) is not the app's to read
    let _ = std::fs::create_dir_all(dir.join("game_files"));
    output(&dir);
    eprintln!("fcop on Android, files in {}", dir.display());
    setup::set_app_folder(dir);
    let _ = crate::platform::window::ANDROID_APP.set(app);
    // on this thread: the window's events may be taken only here (its stack is large: `STACK`)
    let code = crate::start::run(Vec::new());
    // the activity ends first: a process gone while its activity is shown is started again
    with_activity(|env, a| env.call_method(a, jni::jni_str!("end"), jni::jni_sig!("()V"), &[]).map(|_| ()));
    std::thread::sleep(std::time::Duration::from_millis(500));
    crate::platform::kernel32::terminate(code);
}
