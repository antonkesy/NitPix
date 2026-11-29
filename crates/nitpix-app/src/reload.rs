//! Reload on change (R-55, D-96): a thread checks each source's modification time and size, and
//! reports a source whose file (or sequence directory) changed and then stayed the same for one
//! more check, so a file still being written isn't opened half-way. The app reopens the slot in
//! place, keeping its settings.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crossbeam_channel::{Receiver, Sender, unbounded};

/// What is compared: the latest modification time and the total size.
type Stamp = (Option<SystemTime>, u64);

/// A file's stamp; for a sequence (a directory or a `%d` pattern), its directory's files'.
fn stamp(path: &Path) -> Option<Stamp> {
    let dir = if path.is_dir() {
        Some(path.to_owned())
    } else if path.file_name()?.to_str()?.contains('%') {
        path.parent().map(Path::to_owned)
    } else {
        None
    };
    match dir {
        None => {
            let m = std::fs::metadata(path).ok()?;
            Some((m.modified().ok(), m.len()))
        }
        Some(dir) => {
            let mut stamp: Stamp = (None, 0);
            for entry in std::fs::read_dir(dir).ok()?.flatten() {
                let Ok(m) = entry.metadata() else { continue };
                stamp.0 = stamp.0.max(m.modified().ok());
                stamp.1 += m.len();
            }
            Some(stamp)
        }
    }
}

/// A slot id, its path, its last stamp and a changed stamp seen once.
type Watched = (u64, PathBuf, Option<Stamp>, Option<Option<Stamp>>);

pub(crate) struct Watcher {
    paths: Sender<Vec<(u64, PathBuf)>>,
    changed: Receiver<u64>,
}

impl Watcher {
    /// Checks every `interval`; `wake` is called when a change is reported (to repaint the UI).
    pub(crate) fn new(interval: Duration, wake: impl Fn() + Send + 'static) -> Self {
        let (paths, list) = unbounded::<Vec<(u64, PathBuf)>>();
        let (report, changed) = unbounded();
        // Without the thread nothing is reloaded; the app works otherwise.
        let spawned = std::thread::Builder::new().name("reload watcher".into()).spawn(move || {
            // Per slot id: path, last stamp (`None`: missing), and a new one waiting to be
            // seen twice.
            let mut watched: Vec<Watched> = Vec::new();
            loop {
                match list.recv_timeout(interval) {
                    Ok(new) => {
                        watched = new
                            .into_iter()
                            .map(|(id, path)| {
                                let known = watched.iter().find(|w| w.0 == id).map(|w| w.2);
                                let first = known.unwrap_or_else(|| stamp(&path));
                                (id, path, first, None)
                            })
                            .collect();
                        continue;
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                }
                for (id, path, last, pending) in &mut watched {
                    let now = stamp(path);
                    if now == *last {
                        *pending = None;
                    } else if *pending == Some(now) {
                        // Changed, and the same for a whole interval: done writing.
                        (*last, *pending) = (now, None);
                        if report.send(*id).is_err() {
                            return;
                        }
                        wake();
                    } else {
                        *pending = Some(now);
                    }
                }
            }
        });
        if let Err(e) = spawned {
            tracing::error!("starting the reload watcher: {e}");
        }
        Self { paths, changed }
    }

    /// Watches these (slot id, path) pairs from now on.
    pub(crate) fn watch(&self, paths: Vec<(u64, PathBuf)>) {
        // The watcher thread only ends with this handle (or never started).
        drop(self.paths.send(paths));
    }

    /// Slot ids whose files changed since the last call.
    pub(crate) fn changed(&self) -> Vec<u64> {
        self.changed.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_55_a_changed_file_is_reported_once_it_is_stable() {
        let dir = std::env::temp_dir().join(format!("nitpix-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.bin");
        std::fs::write(&file, b"one").unwrap();
        let watcher = Watcher::new(Duration::from_millis(40), || {});
        watcher.watch(vec![(7, file.clone()), (8, dir.join("missing.bin"))]);
        std::thread::sleep(Duration::from_millis(150));
        assert!(watcher.changed().is_empty(), "nothing changed yet");

        std::fs::write(&file, b"two, longer").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while seen.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            seen = watcher.changed();
        }
        assert_eq!(seen, [7]);
        std::thread::sleep(Duration::from_millis(150));
        assert!(watcher.changed().is_empty(), "reported once");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
