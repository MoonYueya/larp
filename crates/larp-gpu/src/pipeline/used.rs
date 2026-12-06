//! The graphics pipelines draws have asked for, across runs, made and kept
//! at the start (`LARP_KEEP_USED=1`; off unless asked for).
//!
//! A graphics pipeline made at the menu with nothing asking for it is
//! released, its blob on disk (`super::make`, [`super::make::Pending`]'s
//! making), and the first draw with it makes it again on the thread that
//! asks. Loaded from a blob that is milliseconds for one; a place seen for
//! the first time in a run draws with hundreds in a frame, one after the
//! other on that thread, and a blob the host refuses is compiled there.
//! One PC (Ryzen 5 7500F, RTX 3080 Ti, 2026-12-05): frames of 0.4 to 7.4 s
//! every 10 to 25 s of driving, the card at 0 % meanwhile, in every run
//! anew, and none for four minutes once the places had been seen.
//!
//! So the key of every graphics pipeline a draw asks for is written to
//! `used-pipelines.txt`, a line each, as it is first asked in a run: also
//! one an earlier run wrote, so the file's order is that of last use. At
//! the next start the workers make the most recently used of them at the
//! menu, with the others, and they are kept.
//!
//! Kept pipelines stay in the PC's and the driver's memory for the run
//! (all 95,000 took 11.7 GB), so the list has a limit: the
//! `LARP_KEEP_USED_MAX` most recently used (4096 unless set), the others
//! forgotten when a start reads the file and writes it again without them.
//!
//! The file lies with the blobs it speaks of (`|| super::blobs::entries_dir().map(Path::to_path_buf)`): a
//! blob store is one adapter's, driver's and capture mode's, and so is
//! what was drawn with from it. Without such a folder nothing is kept.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const FILE: &str = "used-pipelines.txt";
/// The keys kept without `LARP_KEEP_USED_MAX`.
const MAX: usize = 4096;

/// `LARP_KEEP_USED=1`: off unless asked for.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_KEEP_USED").is_ok_and(|v| v.trim() == "1"))
}

/// `LARP_KEEP_USED_MAX`: how many keys are kept ([`MAX`] unless it is a
/// number above 0).
fn max() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("LARP_KEEP_USED_MAX").ok().and_then(|v| v.trim().parse().ok()).filter(|n| *n > 0).unwrap_or(MAX)
    })
}

/// The `max` most recently used keys of the file's text, the most recent
/// last: its whole lines of a key's form (a line cut short by a run that
/// ended while writing is left out), each key at its last line.
fn recent(text: &str, max: usize) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut keys: Vec<&str> = text
        .lines()
        .rev()
        .filter(|l| l.len() == 32 && l.bytes().all(|b| b.is_ascii_hexdigit()))
        .filter(|l| seen.insert(*l))
        .take(max)
        .collect();
    keys.reverse();
    keys
}

/// What a run knows of the list.
struct Used {
    /// The keys earlier runs left, as this start kept them.
    earlier: HashSet<String>,
    /// Those this run has written.
    noted: HashSet<String>,
    /// The file, to append to.
    file: Option<std::fs::File>,
}

impl Used {
    /// Reads the list in `dir`, keeps its `max` most recent keys and, when
    /// the file needs pruning or a final newline, rewrites it before appending.
    fn open(dir: &Path, max: usize) -> Used {
        let path = dir.join(FILE);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let kept = recent(&text, max);
        // A run can end after the last hex digit but before the newline.
        // Separate that valid key from the next append.
        let unended = !text.is_empty() && !text.ends_with('\n');
        let mut rewritten = false;
        if unended || text.lines().count() > kept.len() {
            let whole: String = kept.iter().map(|k| format!("{k}\n")).collect();
            let tmp = dir.join(format!("{FILE}.tmp"));
            rewritten = std::fs::write(&tmp, whole).and_then(|()| std::fs::rename(&tmp, &path)).is_ok();
            if !rewritten {
                let _ = std::fs::remove_file(&tmp);
            }
        }
        let earlier = kept.into_iter().map(str::to_owned).collect();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        // The file could not be written again (another program holds it open)
        // and still ends in the middle of a line: that line is ended before a
        // key is appended, and where not even that can be written this run
        // writes none.
        if unended && !rewritten && file.as_mut().is_some_and(|f| f.write_all(b"\n").is_err()) {
            file = None;
        }
        Used { earlier, noted: HashSet::new(), file }
    }

    /// A draw asked for `key`: written once a run, at the file's end.
    fn note(&mut self, key: &str) {
        if !self.noted.insert(key.to_owned()) {
            return;
        }
        if let Some(file) = self.file.as_mut() {
            let _ = file.write_all(format!("{key}\n").as_bytes());
        }
    }
}

/// The list, once the blobs' folder is known ([`with`]).
static USED: Mutex<Option<Used>> = Mutex::new(None);

/// `f` with the list, read at the first call that finds the blobs' folder;
/// `None` while there is none.
fn with<T>(dir: impl FnOnce() -> Option<PathBuf>, f: impl FnOnce(&mut Used) -> T) -> Option<T> {
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    if used.is_none() {
        let dir = dir()?;
        let read = Used::open(&dir, max());
        tracing::info!(
            keys = read.earlier.len(),
            at_most = max(),
            folder = %dir.display(),
            "pipelines: the graphics pipelines draws of earlier runs asked for are made at the start and kept (LARP_KEEP_USED, LARP_KEEP_USED_MAX)"
        );
        *used = Some(read);
    }
    used.as_mut().map(f)
}

/// Whether a draw of an earlier run asked for the pipeline with `key`: it
/// is made at the start and kept.
pub(crate) fn wanted(key: &str) -> bool {
    on() && with(|| super::blobs::entries_dir().map(Path::to_path_buf), |used| used.earlier.contains(key)).unwrap_or(false)
}

/// A draw asked for the graphics pipeline with `key` for the first time in
/// this run.
pub(crate) fn note(key: &str) {
    if on() {
        with(|| super::blobs::entries_dir().map(Path::to_path_buf), |used| used.note(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef";
    const B: &str = "ffffffffffffffffffffffffffffffff";
    const C: &str = "00112233445566778899aabbccddeeff";

    #[test]
    fn appending_after_a_complete_key_without_a_newline_preserves_both_keys() {
        let dir = std::env::temp_dir().join(format!("larp-used-newline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), A).unwrap();
        let mut run = Used::open(&dir, 2);
        run.note(B);
        drop(run);

        let next = Used::open(&dir, 2);
        assert!(next.earlier.contains(A) && next.earlier.contains(B));
        drop(next);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn locked_rewrite_does_not_join_keys() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("used-locked-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(FILE);
        std::fs::write(&path, A).unwrap();
        // Allow concurrent reads and writes, but deny replacement while the reader is open.
        let reader = std::fs::OpenOptions::new().read(true).share_mode(3).open(&path).unwrap();
        let mut run = Used::open(&dir, 2);
        run.note(B);
        drop(run);
        drop(reader);
        let bytes = std::fs::read_to_string(&path).unwrap();
        let next = Used::open(&dir, 2);
        let saved = (next.earlier.contains(A), next.earlier.contains(B));
        drop(next);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(saved, (true, true), "history after append: {bytes:?}");
    }

    #[test]
    fn the_most_recent_keys_are_kept_each_at_its_last_line() {
        let text = format!("{A}\n\n{B}\n0123456789abcdef\nnot a key at all, thirty-two long!\n{A}\n{C}\n");
        assert_eq!(recent(&text, 10), [B, A, C]);
        assert_eq!(recent(&text, 2), [A, C]);
        assert!(recent("", 2).is_empty());
    }

    #[test]
    fn a_start_forgets_what_is_past_the_limit_and_a_draw_renews_a_key() {
        let dir = std::env::temp_dir().join(format!("larp-used-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut first = Used::open(&dir, 2);
        assert!(first.earlier.is_empty());
        for key in [A, B, C, A, A] {
            first.note(key);
        }
        drop(first);
        // Written once each, in the order of their first draw of the run.
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{A}\n{B}\n{C}\n"));
        let mut second = Used::open(&dir, 2);
        assert!(!second.earlier.contains(A) && second.earlier.contains(B) && second.earlier.contains(C));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{B}\n{C}\n"));
        // B is drawn with again: the next start keeps it over C.
        second.note(B);
        drop(second);
        let third = Used::open(&dir, 1);
        assert!(third.earlier.contains(B) && !third.earlier.contains(C));
        drop(third);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
