//! While a file is sent, the computer stays awake: one that sleeps stops the upload, and the
//! message waiting for it is lost. Each send holds an [`Awake`]; the last one let go lets it sleep.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;

static JOBS: AtomicUsize = AtomicUsize::new(0);
/// Whether the thread that holds the computer awake runs.
static HOLDING: Mutex<bool> = Mutex::new(false);

/// Keeps the computer awake until it is dropped.
pub struct Awake(());

pub fn hold() -> Awake {
    JOBS.fetch_add(1, Ordering::SeqCst);
    let mut holding = HOLDING.lock();
    if !*holding {
        *holding = true;
        std::thread::Builder::new().name("keep awake".into()).spawn(hold_while_busy).ok();
    }
    Awake(())
}

impl Drop for Awake {
    fn drop(&mut self) {
        JOBS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a file is still being sent.
#[allow(dead_code)]
pub fn working() -> bool {
    JOBS.load(Ordering::SeqCst) > 0
}

fn hold_while_busy() {
    let held = Held::take();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let mut holding = HOLDING.lock();
        if JOBS.load(Ordering::SeqCst) == 0 {
            *holding = false;
            break;
        }
    }
    drop(held);
}

/// The system's own hold, for as long as it lives.
struct Held {
    #[cfg(target_os = "macos")]
    child: Option<std::process::Child>,
}

impl Held {
    fn take() -> Held {
        // Windows keeps the system and the screen on while this thread asks it to.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        // A Mac's own tool, which also lets go if this app goes.
        #[cfg(target_os = "macos")]
        let child = std::process::Command::new("/usr/bin/caffeinate").args(["-di", "-w", &std::process::id().to_string()]).spawn().ok();
        Held {
            #[cfg(target_os = "macos")]
            child,
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            SetThreadExecutionState(ES_CONTINUOUS);
        }
        #[cfg(target_os = "macos")]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hold_ends_with_the_last_job() {
        let a = hold();
        let b = hold();
        assert!(working());
        drop(a);
        assert!(working());
        drop(b);
        assert!(!working());
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!*HOLDING.lock());
    }
}
