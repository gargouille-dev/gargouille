//! One Gargouille at a time: the first one started holds a lock in the state directory; another
//! started while it runs asks it to open its window, then exits.
//!
//! Gargouille keeps running when its window closes (background mode): starting it again from the
//! desktop's launcher must bring the window of the one running forward, not start a second one on
//! the same database. The lock is a file lock (`flock`, `LockFileEx`), which the system releases
//! when the process ends, crashed or not; the request is a file beside it, which the running one
//! looks for ([`Instance::take_request`]). No socket, no bus: the same on every platform.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// The lock's file name, in the state directory.
const LOCK: &str = "instance.lock";
/// The request's file name: written by a Gargouille started while another runs.
const REQUEST: &str = "open-window.request";

/// What starting found.
#[derive(Debug)]
pub enum Claim {
    /// No other Gargouille runs: this one does, while it holds this.
    First(Instance),
    /// Another Gargouille runs: [`ask_to_open`] its window.
    Running,
}

/// The running Gargouille's hold on its state directory. Dropping it lets another one start.
#[derive(Debug)]
pub struct Instance {
    /// Held locked while this lives.
    _lock: File,
    request: PathBuf,
}

/// Claims `dir` (the state directory) for this process.
///
/// # Errors
///
/// When the directory cannot be created or the lock file opened or locked for another reason
/// than another Gargouille holding it.
pub fn claim(dir: &Path) -> io::Result<Claim> {
    std::fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Claim::Running),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let request = dir.join(REQUEST);
    // A request left by a Gargouille that asked one that was quitting: not for this one.
    match std::fs::remove_file(&request) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(Claim::First(Instance { _lock: lock, request }))
}

/// Asks the Gargouille running on `dir` to open its window.
///
/// # Errors
///
/// When the request cannot be written.
pub fn ask_to_open(dir: &Path) -> io::Result<()> {
    std::fs::write(dir.join(REQUEST), b"open\n")
}

/// What starting found, once it asked the one running to open its window.
#[derive(Debug)]
pub enum Opened {
    /// No other Gargouille runs: this one does, while it holds this.
    First(Instance),
    /// Another Gargouille runs, and was asked to open its window: whether the request was
    /// written. Either way this one must not run: the other holds the database.
    Asked(io::Result<()>),
}

/// Claims `dir` (the state directory) for this process, or asks the Gargouille holding it to open
/// its window.
///
/// # Errors
///
/// When it cannot tell whether another Gargouille runs ([`claim`]).
pub fn open_or_ask(dir: &Path) -> io::Result<Opened> {
    Ok(match claim(dir)? {
        Claim::First(instance) => Opened::First(instance),
        Claim::Running => Opened::Asked(ask_to_open(dir)),
    })
}

impl Instance {
    /// Whether another Gargouille asked this one to open its window since the last call; the
    /// request is taken, so it is answered once.
    #[must_use]
    pub fn take_request(&self) -> bool {
        std::fs::remove_file(&self.request).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "gargouille-instance-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_second_one_finds_the_first_running_and_its_request_is_taken_once() {
        let dir = TempDir::new();
        let Claim::First(first) = claim(&dir.0).unwrap() else {
            panic!("nothing runs yet")
        };
        assert!(!first.take_request(), "nobody asked");
        assert!(matches!(claim(&dir.0).unwrap(), Claim::Running), "the first one runs");
        ask_to_open(&dir.0).unwrap();
        assert!(first.take_request(), "asked");
        assert!(!first.take_request(), "answered once");
    }

    #[test]
    fn a_second_one_never_runs_even_when_its_request_cannot_be_written() {
        let dir = TempDir::new();
        let Opened::First(_first) = open_or_ask(&dir.0).unwrap() else {
            panic!("nothing runs yet")
        };
        // The request cannot be written: a directory is where it goes.
        std::fs::create_dir_all(dir.0.join(REQUEST)).unwrap();
        let Opened::Asked(asked) = open_or_ask(&dir.0).unwrap() else {
            panic!("the first one runs: the second one must not")
        };
        assert!(asked.is_err(), "the request was not written");
    }

    #[test]
    fn once_the_first_one_ends_the_next_one_runs_without_its_old_request() {
        let dir = TempDir::new();
        let Claim::First(first) = claim(&dir.0).unwrap() else {
            panic!("nothing runs yet")
        };
        ask_to_open(&dir.0).unwrap();
        drop(first);
        let Claim::First(next) = claim(&dir.0).unwrap() else {
            panic!("the first one ended")
        };
        assert!(!next.take_request(), "the request was for the one that ended");
    }
}
