//! One line on stderr that tells what is going on, while stderr is a terminal.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{Builder, JoinHandle};
use std::time::Duration;

const FIRST: Duration = Duration::from_millis(500);
const EVERY: Duration = Duration::from_millis(100);
/// Longer lines would wrap and could not be erased.
const LONGEST: usize = 78;

static IS_DRAWN: AtomicBool = AtomicBool::new(false);

/// The line for one file. Dropping it erases the line.
pub(crate) struct Status {
    line: Arc<Mutex<String>>,
    name: String,
    ticker: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Status {
    /// Shows the line for the file with this name, when it is wanted.
    pub(crate) fn start(name: &str, is_wanted: bool) -> Self {
        let line = Arc::new(Mutex::new(String::new()));
        let is_dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
        let ticker = (is_wanted && !is_dumb && io::stderr().is_terminal()).then(|| {
            let line = Arc::clone(&line);
            let (sender, receiver) = mpsc::channel();
            let thread = Builder::new().spawn(move || {
                let mut pause = FIRST;
                while receiver.recv_timeout(pause) == Err(RecvTimeoutError::Timeout) {
                    draw(&line.lock().unwrap_or_else(PoisonError::into_inner));
                    pause = EVERY;
                }
            });
            // The line is a convenience, and the work goes on without it.
            Some((sender, thread.ok()?))
        });
        Self {
            line,
            name: name.to_owned(),
            ticker: ticker.flatten(),
        }
    }

    /// Tells what is being done now.
    pub(crate) fn show(&self, work: &str) {
        let mut line = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        let text = format!("{}: {work}", self.name);
        let skipped = text.chars().count().saturating_sub(LONGEST);
        *line = text.chars().skip(skipped).collect();
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        if let Some((sender, thread)) = self.ticker.take() {
            drop(sender);
            // The thread cannot fail in a way that matters after the work is done.
            let _ = thread.join();
        }
        erase();
    }
}

fn draw(line: &str) {
    let text = format!("\r\x1b[K{line}");
    if io::stderr().write_all(text.as_bytes()).is_ok() {
        IS_DRAWN.store(true, Ordering::Relaxed);
    }
}

/// Takes the line off the screen.
pub(crate) fn erase() {
    if IS_DRAWN.swap(false, Ordering::Relaxed) {
        // Without a working stderr there is nothing to clean.
        let _ = io::stderr().write_all(b"\r\x1b[K");
    }
}
