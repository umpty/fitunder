//! Stops at once on Ctrl-C and on a termination signal, without leftovers.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus};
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

/// Starts a program that a signal will stop, and returns what it writes.
pub(crate) fn start(
    command: &mut Command,
) -> io::Result<(Option<ChildStdout>, Option<ChildStderr>)> {
    // Held while it starts, so that no signal comes between.
    let mut held = held();
    let mut child = command.spawn()?;
    let pipes = (child.stdout.take(), child.stderr.take());
    held.child = Some(child);
    Ok(pipes)
}

/// Waits for the end of the program that was started.
pub(crate) fn wait() -> io::Result<ExitStatus> {
    let child = held().child.take();
    child.ok_or(io::ErrorKind::NotFound)?.wait()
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
