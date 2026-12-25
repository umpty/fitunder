//! Stops at once on Ctrl-C and on a termination signal, without leftovers.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use signal_hook::consts::{SIGINT, SIGTERM};

const KILLED_BY_SIGNAL: i32 = 128;
const EVERY: Duration = Duration::from_millis(50);

/// What has to go when the program does.
struct Held {
    directory: Option<PathBuf>,
    child: Option<Child>,
}

static HELD: Mutex<Held> = Mutex::new(Held {
    directory: None,
    child: None,
});

fn held() -> MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Remembers the directory that a signal has to remove.
pub(crate) fn remove_on_signal(directory: Option<PathBuf>) {
    held().directory = directory;
}

/// Remembers the program that a signal has to stop.
pub(crate) fn kill_on_signal(child: Child) {
    held().child = Some(child);
}

/// Gives the program back, to wait for its end.
pub(crate) fn finished() -> Option<Child> {
    held().child.take()
}

/// Watches for signals in a thread of its own.
pub(crate) fn watch() -> io::Result<()> {
    let signal = Arc::new(AtomicUsize::new(0));
    for (number, value) in [(SIGINT, 2), (SIGTERM, 15)] {
        signal_hook::flag::register_usize(number, Arc::clone(&signal), value)?;
    }
    std::thread::Builder::new().spawn(move || {
        loop {
            std::thread::sleep(EVERY);
            let number = signal.load(Ordering::Relaxed);
            if number != 0 {
                stop(number);
            }
        }
    })?;
    Ok(())
}

/// Ends everything. The lock is never given back, so nothing new can start.
fn stop(number: usize) -> ! {
    let mut held = held();
    if let Some(child) = &mut held.child {
        // It may have ended by itself in this moment.
        let _ = child.kill();
        let _ = child.wait();
    }
    if let Some(directory) = &held.directory {
        // What cannot be removed now, the next run removes.
        let _ = fs::remove_dir_all(directory);
    }
    crate::status::erase();
    std::process::exit(KILLED_BY_SIGNAL + i32::try_from(number).unwrap_or_default());
}
