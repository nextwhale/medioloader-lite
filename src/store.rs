// SPDX-License-Identifier: GPL-3.0-only
//! Atomic JSON files in the app's data directory (spec §6.2): a reader that
//! never panics on a hostile disk state, and a writer that no crash can
//! leave half-written.
//!
//! The directory comes from the caller. Later tasks pass
//! `nsh_core::data_dir()` (which is `None` off the engine thread, so plain
//! `cargo test` cannot use it); these functions take a `&Path` and stay
//! testable.
//!
//! The files themselves hold the user's history (`promo_seen`, task URLs),
//! so they are written owner-read/write-only, and the scratch files a crash
//! strands in the directory are swept by [`sweep_stale`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// How many `.corrupt` slots one name may hold before the oldest is
/// replaced: repeated failures keep their evidence, a hostile directory
/// cannot grow forever.
const CORRUPT_SLOTS: u32 = 9;

/// How old a scratch file must be before [`sweep_stale`] takes it: far past
/// any write in flight, so a sweep cannot race a live writer.
const STALE_TMP_MAX: Duration = Duration::from_secs(60 * 60);

/// Whether this process has cleaned its data directory yet.
static SWEPT: Once = Once::new();

/// `name` in `dir` as `T`, or `None` when there is no usable file: missing,
/// unreadable (a directory in the name's place, a permission wall), not
/// JSON, or JSON that is not a `T`. It never panics — the disk is the user's,
/// and a settings file can be anything a crash left behind.
///
/// Bytes that exist and cannot be read as `T` move aside to
/// `<name>.corrupt` rather than being overwritten by the next save: that file
/// is what a user attaches to an issue, and taking it out of the way means
/// the reader stops re-reading it every launch. A file that could not be read
/// at all is left where it is, since renaming it would destroy something we
/// never saw.
pub fn read_json<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let bytes = fs::read(dir.join(name)).ok()?;
    match serde_json::from_slice::<T>(&bytes) {
        Ok(value) => Some(value),
        Err(_) => {
            quarantine(dir, name);
            None
        }
    }
}

/// Write `value` as `name` in `dir`, creating the directory. The bytes go to
/// a scratch file and are flushed before `rename` puts them in place, so a
/// reader sees either the whole old file or the whole new one — and a
/// half-written file can never be mistaken for a real one (spec §6.2).
///
/// The scratch name is `<name>.<pid>.<seq>.tmp`: two processes, or two
/// threads of this one, never write into the same scratch file.
pub fn write_json_atomic<T: Serialize>(dir: &Path, name: &str, value: &T) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    // Compact, not pretty: `tasks.json` is rewritten on a timer and the
    // human-facing files stay one-line JSON either way.
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    let tmp = temp_name(dir, name);
    let written = (|| -> io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        // Owner-only before a byte lands, so the mode is never the one the
        // umask happens to allow: these files carry the domains the user
        // visited and where their downloads sit, and the promise is that
        // stays on the machine (spec §1). `rename` carries the mode over.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        // `rename` is only atomic about the *name*; without the flush a
        // power loss can leave the new name pointing at empty bytes.
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dir.join(name))
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    // Once per process, on the first write that succeeded: a kill between
    // the scratch file's creation and its `rename` strands one, and nothing
    // else removes it — spec §12.3's "free space" clears `cache/`, `logs/`
    // and `*.part`, and counting these there would change what that button
    // promises. A directory outside the app's own gets one `sweep_stale`
    // call from whoever owns it.
    SWEPT.call_once(|| {
        sweep_stale(dir);
    });
    Ok(())
}

/// Remove the scratch files an interrupted write left in `dir`, returning how
/// many bytes went with them.
///
/// A process killed between the scratch file's creation and its `rename`
/// strands one per crash, and nothing else in the app would notice: spec
/// §12.3's "free space" button clears `cache/`, `logs/` and `*.part`, and
/// folding these in there would quietly change what that button promises. So
/// the store cleans its own mess instead, once per process from
/// [`write_json_atomic`].
///
/// Only names this module writes (`<name>.<pid>.<seq>.tmp`) older than an
/// hour: a write in flight by another process keeps its file, and so does any
/// `.tmp` the user put there. Silence on failure — a sweep is tidiness, not a
/// step a caller could act on.
pub fn sweep_stale(dir: &Path) -> u64 {
    sweep_older_than(dir, STALE_TMP_MAX)
}

fn sweep_older_than(dir: &Path, max_age: Duration) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut freed = 0;
    for entry in entries.flatten() {
        if !is_scratch_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let stale = meta
            .modified()
            .ok()
            .and_then(|written| now.duration_since(written).ok())
            .is_some_and(|age| age > max_age);
        if stale && fs::remove_file(entry.path()).is_ok() {
            freed += meta.len();
        }
    }
    freed
}

/// Whether `name` is one of this module's scratch files: a base name, then a
/// numeric pid, then a numeric sequence, under `.tmp`.
fn is_scratch_name(name: &str) -> bool {
    let Some(body) = name.strip_suffix(".tmp") else {
        return false;
    };
    let mut parts = body.rsplitn(3, '.');
    let (Some(seq), Some(pid), Some(base)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !base.is_empty()
        && !seq.is_empty()
        && !pid.is_empty()
        && seq.bytes().all(|byte| byte.is_ascii_digit())
        && pid.bytes().all(|byte| byte.is_ascii_digit())
}

/// A scratch path for one write, unique within this process.
fn temp_name(dir: &Path, name: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    dir.join(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Move an unreadable `name` out of the reader's way, into the first free
/// `.corrupt` slot. Best effort: a disk that will not rename is not a
/// reason to fail a read that has already decided to fall back.
fn quarantine(dir: &Path, name: &str) {
    let slot = (1..=CORRUPT_SLOTS)
        .map(|slot| corrupt_name(name, slot))
        .find(|candidate| !dir.join(candidate).exists())
        // Every slot is taken: replace the first, so the newest bad file is
        // the one that survives.
        .unwrap_or_else(|| corrupt_name(name, 1));
    let _ = fs::rename(dir.join(name), dir.join(slot));
}

fn corrupt_name(name: &str, slot: u32) -> String {
    match slot {
        1 => format!("{name}.corrupt"),
        slot => format!("{name}.corrupt.{slot}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Doc {
        a: u32,
        b: String,
    }

    fn dir_named(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "medioloader-store-{}-{}-{}",
            tag,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn doc(a: u32, b: &str) -> Doc {
        Doc {
            a,
            b: b.to_string(),
        }
    }

    #[test]
    fn read_json_gives_nothing_for_a_missing_file() {
        let dir = dir_named("missing");
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, None);
        // Nothing is invented, and no `.corrupt` slot is spent on a file
        // that was never there.
        assert!(names_in(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_json_returns_a_whole_file() {
        let dir = dir_named("whole");
        write_json_atomic(&dir, "doc.json", &doc(7, "seven")).unwrap();
        let read: Option<Doc> = read_json(&dir, "doc.json");
        assert_eq!(read, Some(doc(7, "seven")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_json_quarantines_truncated_json_and_keeps_its_bytes() {
        let dir = dir_named("truncated");
        let broken = r#"{"a": 1, "b": "half"#;
        std::fs::write(dir.join("settings.json"), broken).unwrap();
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, None);
        assert_eq!(names_in(&dir), vec!["settings.json.corrupt"]);
        // The bytes survive: that file is what a user attaches to an issue.
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.corrupt")).unwrap(),
            broken
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_json_quarantines_an_empty_file() {
        let dir = dir_named("empty");
        std::fs::write(dir.join("tasks.json"), "").unwrap();
        let read: Option<Doc> = read_json(&dir, "tasks.json");
        assert_eq!(read, None);
        assert_eq!(names_in(&dir), vec!["tasks.json.corrupt"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_json_quarantines_a_valid_file_of_the_wrong_shape() {
        let dir = dir_named("shape");
        std::fs::write(dir.join("settings.json"), "[1, 2, 3]").unwrap();
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, None);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.corrupt")).unwrap(),
            "[1, 2, 3]"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_json_leaves_alone_what_it_cannot_read_as_a_file() {
        // A directory wearing the file's name is the user's, not corruption:
        // the read fails, nothing is renamed, and the caller falls back.
        let dir = dir_named("unreadable");
        std::fs::create_dir(dir.join("settings.json")).unwrap();
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, None);
        assert_eq!(names_in(&dir), vec!["settings.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_bad_file_gets_its_own_corrupt_slot() {
        let dir = dir_named("two-bad");
        std::fs::write(dir.join("settings.json"), "{oops").unwrap();
        let first: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(first, None);
        std::fs::write(dir.join("settings.json"), "{oops again").unwrap();
        let second: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(second, None);
        assert_eq!(
            names_in(&dir),
            vec!["settings.json.corrupt", "settings.json.corrupt.2"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_json_atomic_creates_the_directory_and_leaves_no_temp() {
        let dir = dir_named("mkdir").join("nested").join("deeper");
        write_json_atomic(&dir, "settings.json", &doc(1, "one")).unwrap();
        assert_eq!(names_in(&dir), vec!["settings.json"]);
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, Some(doc(1, "one")));
        std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn the_temp_name_carries_the_pid_and_a_sequence() {
        let dir = Path::new("/tmp");
        let first = temp_name(dir, "settings.json");
        let second = temp_name(dir, "settings.json");
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("settings.json."));
        assert!(name.ends_with(".tmp"));
        assert!(name.contains(&std::process::id().to_string()), "{name}");
        // Two writes in flight never share a scratch file.
        assert_ne!(first, second);
    }

    #[test]
    fn a_hundred_writes_leave_the_last_value_and_no_scratch() {
        let dir = dir_named("hundred");
        for i in 0..100u32 {
            write_json_atomic(&dir, "tasks.json", &doc(i, &format!("n{i}"))).unwrap();
        }
        let read: Option<Doc> = read_json(&dir, "tasks.json");
        assert_eq!(read, Some(doc(99, "n99")));
        assert_eq!(names_in(&dir), vec!["tasks.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_overwrite_swaps_the_inode_rather_than_writing_in_place() {
        use std::os::unix::fs::MetadataExt;
        let dir = dir_named("inode");
        write_json_atomic(&dir, "settings.json", &doc(1, "one")).unwrap();
        let first = std::fs::metadata(dir.join("settings.json")).unwrap().ino();
        write_json_atomic(&dir, "settings.json", &doc(2, "two")).unwrap();
        let second = std::fs::metadata(dir.join("settings.json")).unwrap().ino();
        // Writing over the same inode is what lets a concurrent reader catch
        // a truncated file; the scratch file plus `rename` gives the new
        // content a new inode, and the old one keeps its bytes until every
        // reader of it is done.
        assert_ne!(first, second, "the overwrite wrote in place");
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, Some(doc(2, "two")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_written_file_is_owner_readable_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir_named("mode");
        write_json_atomic(&dir, "settings.json", &doc(1, "one")).unwrap();
        let mode = std::fs::metadata(dir.join("settings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the file is world-readable");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stranded_scratch_file_is_swept_and_counted() {
        let dir = dir_named("sweep");
        write_json_atomic(&dir, "settings.json", &doc(1, "one")).unwrap();
        // The shape a write killed between `create` and `rename` leaves.
        let stranded = "settings.json.4242.0.tmp";
        let stranded_bytes = 4096;
        std::fs::write(dir.join(stranded), vec![b'x'; stranded_bytes]).unwrap();
        // Three things that are not this module's scratch files.
        std::fs::write(dir.join("notes.2024.tmp"), "keep").unwrap();
        std::fs::write(dir.join("settings.tmp"), "keep").unwrap();
        std::fs::write(dir.join("readme.txt"), "keep").unwrap();

        // A write in flight is younger than the hour the sweep waits for.
        assert_eq!(sweep_stale(&dir), 0);
        assert!(dir.join(stranded).exists());

        // Past it, the file is the sweep's: counted, removed, and nothing
        // else touched.
        assert_eq!(
            sweep_older_than(&dir, Duration::ZERO),
            stranded_bytes as u64
        );
        assert!(!dir.join(stranded).exists());
        for kept in [
            "notes.2024.tmp",
            "settings.tmp",
            "readme.txt",
            "settings.json",
        ] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        // A directory that is not there has nothing to sweep.
        assert_eq!(sweep_stale(&dir.join("nowhere")), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_full_set_of_corrupt_slots_reuses_the_first() {
        let dir = dir_named("slots");
        std::fs::write(dir.join("settings.json.corrupt"), b"oldest").unwrap();
        for slot in 2..=CORRUPT_SLOTS {
            std::fs::write(
                dir.join(format!("settings.json.corrupt.{slot}")),
                format!("old-{slot}"),
            )
            .unwrap();
        }
        std::fs::write(dir.join("settings.json"), "{newest").unwrap();
        let read: Option<Doc> = read_json(&dir, "settings.json");
        assert_eq!(read, None);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.corrupt")).unwrap(),
            "{newest",
            "the newest bad file is the one that survives"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.corrupt.2")).unwrap(),
            "old-2"
        );
        // Nine slots, no tenth file, and the bad one left the reader's way.
        let kept = names_in(&dir);
        assert_eq!(kept.len(), CORRUPT_SLOTS as usize, "{kept:?}");
        assert!(!kept.contains(&"settings.json".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
