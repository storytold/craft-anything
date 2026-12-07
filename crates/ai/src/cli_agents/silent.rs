//! A turn of an agent that prints nothing until it is done (Hermes's one-shot `-z`, #1692).
//!
//! Its silence alone says nothing: a turn that is thinking, waiting on its model or building
//! looks the same on stdout as one that has stalled. So the turn is judged on what can be seen
//! from outside while its process is alive: its own output (any line on stdout or stderr) and the
//! files in its working folder changing. When neither shows for [`SILENT_TURN_LIMIT`], the turn is
//! ended with [`crate::FailureKind::NoProgress`] instead of waiting for the process's idle
//! deadline (hours, for a builder). A quiet turn that keeps writing files is never ended by this.
//!
//! CPU time and child processes are not read: the platform layer doesn't report them, and a turn
//! waiting on a remote model uses neither, so they wouldn't tell a slow answer from a stall.

use std::collections::hash_map::DefaultHasher;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long a turn of an agent that reports nothing until it is done may show no sign of work
/// (no output, no file changed in its folder) before it is ended. The one place this is set:
/// adapters that need the watch return it from
/// [`AgentAdapter::silent_turn`](super::adapters::AgentAdapter::silent_turn).
pub const SILENT_TURN_LIMIT: Duration = Duration::from_secs(20 * 60);

/// At most this many folder entries are looked at per look; a bigger folder is watched in part
/// (the entries met first), which can only make a turn look alive, never stalled.
const MAX_ENTRIES: usize = 20_000;
/// Folders deeper than this under the working folder aren't looked into.
const MAX_DEPTH: usize = 32;

/// What an adapter says about a turn that prints nothing until it's done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SilentTurn {
    /// How long the turn may show no sign of work.
    pub limit: Duration,
    /// What to suggest when a turn is ended for it.
    pub fix: &'static str,
}

/// The time of the turn's last sign of work, shared by the output readers, the folder watcher
/// and the process's cancel check.
#[derive(Debug)]
pub struct Liveness {
    start: Instant,
    /// Milliseconds after `start` of the last sign of work.
    last: AtomicU64,
    limit: Duration,
    /// Set when the limit passed: the turn was ended by this, not by the person or a deadline.
    expired: AtomicBool,
    /// Set once the run is over, so the watcher stops.
    done: AtomicBool,
}

impl Liveness {
    pub fn new(limit: Duration) -> Arc<Self> {
        Arc::new(Self { start: Instant::now(), last: AtomicU64::new(0), limit, expired: AtomicBool::new(false), done: AtomicBool::new(false) })
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Something showed the turn is working.
    pub fn saw_sign(&self) {
        self.saw_sign_at(self.now_ms());
    }

    fn saw_sign_at(&self, ms: u64) {
        self.last.fetch_max(ms, Ordering::SeqCst);
    }

    /// True once the turn has shown no sign of work for the limit (and from then on).
    pub fn check(&self) -> bool {
        self.check_at(self.now_ms())
    }

    fn check_at(&self, ms: u64) -> bool {
        if self.expired.load(Ordering::SeqCst) {
            return true;
        }
        let quiet = Duration::from_millis(ms.saturating_sub(self.last.load(Ordering::SeqCst)));
        if quiet >= self.limit {
            self.expired.store(true, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// Whether the turn was ended for showing no sign of work.
    pub fn expired(&self) -> bool {
        self.expired.load(Ordering::SeqCst)
    }

    pub fn limit(&self) -> Duration {
        self.limit
    }

    /// The run is over: the watcher stops at its next step.
    pub fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

/// Watch `folder` on a thread of its own, counting any change in it as a sign of work, until
/// [`Liveness::finish`]. Top-level entries named in `skip` (Craft Anything's own files beside
/// app/, which it writes itself) aren't looked at. Returns false when the thread couldn't start,
/// so the caller keeps its other deadlines.
pub fn watch_folder(folder: PathBuf, skip: &'static [&'static str], live: Arc<Liveness>) -> bool {
    // Look a few times within the limit, but not so often that a big folder costs much.
    let every = (live.limit / 8).clamp(Duration::from_millis(100), Duration::from_secs(30));
    std::thread::Builder::new()
        .name("silent-turn-watch".into())
        .spawn(move || {
            let mut seen = fingerprint(&folder, skip);
            loop {
                // Short steps, so the thread ends soon after the run does.
                let until = Instant::now() + every;
                while Instant::now() < until {
                    if live.finished() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50).min(every));
                }
                let now = fingerprint(&folder, skip);
                if now != seen {
                    live.saw_sign();
                    seen = now;
                }
            }
        })
        .is_ok()
}

/// A hash of every entry's path, kind, size and modification time under `root`, looked at
/// breadth first up to [`MAX_ENTRIES`] and [`MAX_DEPTH`]. Links aren't followed. Entries that
/// can't be read count as their error, so one that becomes readable is a change.
pub fn fingerprint(root: &Path, skip: &[&str]) -> u64 {
    let mut h = DefaultHasher::new();
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> = std::collections::VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    let mut examined = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                (dir.as_os_str(), e.kind()).hash(&mut h);
                continue;
            }
        };
        for entry in entries {
            examined += 1;
            if examined > MAX_ENTRIES {
                return h.finish();
            }
            let Ok(entry) = entry else { continue };
            let name: OsString = entry.file_name();
            if depth == 0 && skip.iter().any(|s| name.as_os_str() == *s) {
                continue;
            }
            let path = entry.path();
            path.as_os_str().hash(&mut h);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                0xffu8.hash(&mut h);
                continue;
            };
            meta.len().hash(&mut h);
            if let Ok(modified) = meta.modified()
                && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                since.as_nanos().hash(&mut h);
            }
            let kind = meta.file_type();
            (kind.is_dir(), kind.is_symlink()).hash(&mut h);
            if kind.is_dir() && depth < MAX_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_stalled_only_after_the_whole_limit_without_a_sign() {
        // The clock is driven by hand: milliseconds after the turn started.
        let live = Liveness::new(Duration::from_millis(300));
        assert!(!live.check_at(299));
        live.saw_sign_at(200);
        assert!(!live.check_at(400), "a sign 200 ms ago restarts the limit");
        live.saw_sign_at(100);
        assert!(!live.check_at(499), "an older sign doesn't move the last one back");
        assert!(live.check_at(500), "the whole limit since the last sign");
        live.saw_sign_at(600);
        assert!(live.check_at(601) && live.expired(), "once ended, a late sign doesn't revive it");
    }

    #[test]
    fn the_fingerprint_changes_with_files_and_skips_our_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("app/src")).unwrap();
        std::fs::write(d.path().join("feed.json"), b"[]").unwrap();
        let skip: &[&str] = &["feed.json"];
        let first = fingerprint(d.path(), skip);
        assert_eq!(first, fingerprint(d.path(), skip), "nothing changed");
        std::fs::write(d.path().join("feed.json"), b"[1, 2, 3]").unwrap();
        assert_eq!(first, fingerprint(d.path(), skip), "our own file is not the agent's work");
        std::fs::write(d.path().join("app/src/main.rs"), b"fn main() {}").unwrap();
        let second = fingerprint(d.path(), skip);
        assert_ne!(first, second, "a new file deep in app/");
        std::fs::write(d.path().join("app/src/main.rs"), b"fn main() { println!(); }").unwrap();
        assert_ne!(second, fingerprint(d.path(), skip), "a file that grew");
    }

    #[test]
    fn a_missing_folder_has_a_steady_fingerprint() {
        let d = tempfile::tempdir().unwrap();
        let gone = d.path().join("nope");
        assert_eq!(fingerprint(&gone, &[]), fingerprint(&gone, &[]));
    }
}
