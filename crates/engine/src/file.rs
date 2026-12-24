//! The file sink (R-18): a download is written under a temporary name and appears under its
//! final name only once it is complete, so a failed or interrupted download never leaves a
//! broken file where a good one is expected.

use crate::{DownloadError, Downloaded, MediaFetcher, Sink, download_track};
use audyne_plugin_api::{Quality, ServiceSession};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};

/// Where the bytes of `target` go until the download is complete: `<target>.part`.
pub fn part_path(target: &Path) -> PathBuf {
    let mut name = OsString::from(target.as_os_str());
    name.push(".part");
    PathBuf::from(name)
}

/// A [`Sink`] that writes one track to `<target>.part` and renames it to `target` on
/// [`commit`](FileSink::commit).
///
/// The part file is created on the first write, replacing any left by an earlier run, and
/// locked until the sink is done with it: a second sink for the same target fails its first
/// write with [`io::ErrorKind::ResourceBusy`] instead of mixing its bytes in. That guard needs
/// a file system that can lock files; on one that can't (some network shares), the sink
/// writes without it, and two sinks for the same target can overwrite each other.
/// [`discard`](Sink::discard) removes it, and so does dropping the sink without committing,
/// which covers a download that stops partway for any reason.
///
/// A target whose name ends in `.part` is refused, so one sink's final name can never be
/// another sink's part file. Trailing dots and spaces don't count, since Windows drops
/// them: `track.flac.part.` would open `track.flac.part` there. So is a target whose path
/// doesn't end in a file name (`music/`, `music/.`, `..` or an empty path).
pub struct FileSink {
    target: PathBuf,
    part: PathBuf,
    file: Option<BufWriter<File>>,
    /// The part file is on disk and is this sink's to remove. Kept apart from `file`, so a
    /// commit that fails after closing the file still removes it.
    part_on_disk: bool,
    /// Bytes were written since the part file was created or last discarded.
    has_bytes: bool,
    /// The part file couldn't be removed or emptied, so it still holds discarded bytes. It is
    /// kept open and locked, so no other sink can claim it, and the next write empties it
    /// first.
    stale: bool,
    /// A write failed partway, so the part file may hold only some of what it was given.
    /// `commit` refuses until a discard clears it.
    write_failed: bool,
}

impl FileSink {
    pub fn new(target: impl Into<PathBuf>) -> Self {
        let target = target.into();
        let part = part_path(&target);
        Self {
            target,
            part,
            file: None,
            part_on_disk: false,
            has_bytes: false,
            stale: false,
            write_failed: false,
        }
    }

    /// Flush the part file to disk and rename it to the final name, replacing a file
    /// already there. Returns the final path.
    ///
    /// Committing a sink nothing was written to is an error: an empty file is never a
    /// track, and no file is created. So is committing after a failed write, which may have
    /// left only part of its bytes in the file.
    pub fn commit(self) -> io::Result<PathBuf> {
        let target = self.target.clone();
        self.commit_to(target)
    }

    /// Like [`commit`](Self::commit), but under another name in place of the one the sink
    /// was made with. A caller uses this when the name depends on what was served, such
    /// as the file extension of the format the route delivered.
    pub fn commit_to(mut self, target: impl Into<PathBuf>) -> io::Result<PathBuf> {
        let target = target.into();
        refuse_bad_target(&target)?;
        if self.write_failed {
            return Err(io::Error::other(
                "an earlier write failed, so the download may be incomplete",
            ));
        }
        // Checked before taking the file, so a part file left by a failed discard stays with
        // `self` and is removed when it drops.
        let file = match self.file.take() {
            Some(file) if self.has_bytes => file,
            other => {
                self.file = other;
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the download wrote no bytes",
                ));
            }
        };
        // Flush and sync before the rename, so the final name never points at bytes that are
        // still only in memory. If any step fails, the file goes back into `self`, still
        // locked, and dropping `self` removes the part file before letting go of the lock.
        let file = match file.into_inner() {
            Ok(file) => file,
            Err(error) => {
                let (error, writer) = error.into_parts();
                self.file = Some(writer);
                return Err(error);
            }
        };
        // Rename while the file is still open and locked, so no other sink can take the part
        // file between the two steps. Both Unix and Windows allow it: std opens files with
        // delete sharing on Windows.
        if let Err(error) = file
            .sync_all()
            .and_then(|()| fs::rename(&self.part, &target))
        {
            self.file = Some(BufWriter::new(file));
            return Err(error);
        }
        self.part_on_disk = false;
        drop(file);
        sync_folder_of(&target);
        Ok(target)
    }

    fn remove_part(&mut self) -> io::Result<()> {
        if !self.part_on_disk {
            self.file = None;
            return Ok(());
        }
        // Remove the name while the file is still open and locked, then close it. Closing
        // first would let another sink claim the part file just before we removed it. Both
        // Unix and Windows allow it: std opens files with delete sharing on Windows.
        // If removing fails, the file stays open and locked, so a retry (the next `discard`
        // or `Drop`) still owns it and can't remove a part file another sink has claimed. It
        // is emptied instead, so a later write still starts from nothing; if even that fails,
        // it is marked stale and the next write empties it first.
        self.has_bytes = false;
        self.write_failed = false;
        match fs::remove_file(&self.part) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                if let Some(writer) = self.file.take() {
                    // Drop the buffered bytes unwritten, then empty the file.
                    let (mut file, _unwritten) = writer.into_parts();
                    self.stale = file.set_len(0).and_then(|()| file.rewind()).is_err();
                    self.file = Some(BufWriter::new(file));
                }
                Err(error)
            }
            _ => {
                self.file = None;
                self.part_on_disk = false;
                self.stale = false;
                Ok(())
            }
        }
    }
}

impl Sink for FileSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        // No bytes, no part file: a sink that only ever got empty writes has nothing to
        // commit, and must not replace a track already saved under the final name.
        if bytes.is_empty() {
            return Ok(());
        }
        let file = match &mut self.file {
            Some(file) => {
                if self.stale {
                    let inner = file.get_mut();
                    inner.set_len(0)?;
                    inner.rewind()?;
                    self.stale = false;
                }
                file
            }
            None => {
                refuse_bad_target(&self.target)?;
                let opened = open_locked(&self.part, &self.target)?;
                self.part_on_disk = true;
                self.file.insert(BufWriter::new(opened))
            }
        };
        if let Err(error) = file.write_all(bytes) {
            self.write_failed = true;
            return Err(error);
        }
        self.has_bytes = true;
        Ok(())
    }

    fn discard(&mut self) -> io::Result<()> {
        self.remove_part()
    }
}

impl Drop for FileSink {
    fn drop(&mut self) {
        // A committed sink has already renamed its part file, so there is nothing to remove.
        if self.part_on_disk
            && let Err(error) = self.remove_part()
        {
            tracing::warn!(%error, part = %self.part.display(), "could not remove the partial file");
        }
    }
}

/// Opens `part` for writing and locks it, then empties it. The lock comes before the
/// truncation, so a part file another sink is writing is left untouched; one left by a crash
/// holds no lock and is overwritten. A part entry that isn't a plain file (a symlink, a
/// folder, a FIFO that would block the open), or that is another name for the track already
/// saved under `target`, is refused before anything is emptied.
fn open_locked(part: &Path, target: &Path) -> io::Result<File> {
    if fs::symlink_metadata(part).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} isn't a plain file, so it isn't a download in progress",
                part.display()
            ),
        ));
    }
    // A claim fails only when another sink renamed the file between our open and our lock:
    // open again, which finds the next part file (or none). Give up after a few tries.
    for _ in 0..3 {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(part)?;
        if let Some(file) = claim(file, part, target)? {
            return Ok(file);
        }
    }
    Err(busy(part))
}

/// Locks `file`, checks that `part` still names it, and empties it. `None` means another
/// sink finished with it after we opened it: it is now that sink's final file, and must not
/// be touched.
fn claim(file: File, part: &Path, target: &Path) -> io::Result<Option<File>> {
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(busy(part)),
        // Some file systems (some network shares) can't lock: write without it.
        Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => {}
        Err(TryLockError::Error(error)) => return Err(error),
    }
    if !still_names(&file, part)? {
        return Ok(None);
    }
    // A hard link to the saved track, or a link swapped in after the check in
    // `open_locked`: emptying it would empty the track.
    if is_file_at(&file, target)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is another name for {}, not a download in progress",
                part.display(),
                target.display()
            ),
        ));
    }
    file.set_len(0)?;
    Ok(Some(file))
}

/// Refuses a target that can't be a track's final name. One whose path doesn't end in its
/// file name (no file name at all, a trailing separator, or a trailing `.` component) would
/// put its part file somewhere else (`music/` gives `music/.part`, `music/.` gives
/// `music/..part`), where it could empty a file it has nothing to do with.
///
/// A final name ending in `.part` could be another sink's part file, so it is refused too.
/// Trailing dots and spaces are ignored first: Windows drops them from a name, so
/// `track.flac.part.` and `track.flac.part ` both open `track.flac.part` there.
fn refuse_bad_target(target: &Path) -> io::Result<()> {
    // `Path::file_name` skips a trailing separator or `.`, but the part file is named from
    // the raw path, so the raw path must end in exactly that name.
    let ends_in_its_name = target.file_name().is_some_and(|name| {
        target
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
    });
    if !ends_in_its_name {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{target:?} names no file to save the track as"),
        ));
    }
    let name = target.file_name().map(|n| n.to_string_lossy());
    let reserved = name.is_some_and(|name| {
        let name = name.trim_end_matches(['.', ' ']);
        name.len() > ".part".len()
            && name
                .get(name.len() - ".part".len()..)
                .is_some_and(|end| end.eq_ignore_ascii_case(".part"))
    });
    if reserved {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} ends in .part, the name used for downloads in progress",
                target.display()
            ),
        ));
    }
    Ok(())
}

/// Whether `path` still names the open `file`. On Unix this compares device and inode from
/// metadata, which needs no read permission on the file (a stale part file may be
/// write-only). It reads the entry itself, not what it links to, so a link put in place of
/// the part file never counts as it.
#[cfg(unix)]
fn still_names(file: &File, path: &Path) -> io::Result<bool> {
    same_inode(file, fs::symlink_metadata(path))
}

/// Whether `path`, or the file it links to, is the open `file`.
#[cfg(unix)]
fn is_file_at(file: &File, path: &Path) -> io::Result<bool> {
    same_inode(file, fs::metadata(path))
}

#[cfg(unix)]
fn same_inode(file: &File, at_path: io::Result<fs::Metadata>) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let opened = file.metadata()?;
    match at_path {
        Ok(at_path) => Ok(at_path.dev() == opened.dev() && at_path.ino() == opened.ino()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(not(unix))]
fn still_names(file: &File, path: &Path) -> io::Result<bool> {
    is_file_at(file, path)
}

#[cfg(not(unix))]
fn is_file_at(file: &File, path: &Path) -> io::Result<bool> {
    let opened = same_file::Handle::from_file(file.try_clone()?)?;
    match same_file::Handle::from_path(path) {
        Ok(at_path) => Ok(at_path == opened),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn busy(part: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::ResourceBusy,
        format!("another download is already writing {}", part.display()),
    )
}

/// After a rename, try to sync the folder too, so the new name survives a power cut. Unix
/// only (Windows has no way to open a folder for this), and best effort: the file itself is
/// already safe on disk, so a failure here is only logged and the commit still succeeds.
fn sync_folder_of(target: &Path) {
    #[cfg(unix)]
    {
        let folder = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if let Err(error) = File::open(folder).and_then(|f| f.sync_all()) {
            tracing::warn!(%error, folder = %folder.display(), "could not sync the folder after saving");
        }
    }
    #[cfg(not(unix))]
    let _ = target;
}

/// Download one track and save it as `target`, through a [`FileSink`].
///
/// The file appears under `target` only when every byte has arrived and the plan's decryptor
/// has finished. An error never creates or replaces the file under `target`. The part file
/// this sink wrote is removed (best effort: a failure to remove it is logged), but one left
/// by an earlier crash stays if this download fails before writing a byte.
pub async fn download_to_file(
    session: &dyn ServiceSession,
    fetcher: &dyn MediaFetcher,
    track_id: &str,
    max_quality: Quality,
    target: &Path,
) -> Result<Downloaded, DownloadError> {
    let mut sink = FileSink::new(target);
    let done = download_track(session, fetcher, track_id, max_quality, &mut sink).await?;
    if let Err(source) = sink.commit() {
        // The routes that failed before the one that served still belong in the report.
        return Err(DownloadError::Sink {
            source,
            attempts: done.attempts,
        });
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_file_renamed_after_it_was_opened_is_left_alone() {
        // A second sink opens the part file; before it locks it, the first sink commits,
        // renaming that same file to its final name and unlocking it.
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let part = part_path(&target);
        fs::write(&part, b"the finished track").unwrap();
        let opened_too_early = OpenOptions::new().write(true).open(&part).unwrap();
        fs::rename(&part, &target).unwrap();

        assert!(claim(opened_too_early, &part, &target).unwrap().is_none());
        assert_eq!(fs::read(&target).unwrap(), b"the finished track");
    }

    #[test]
    fn a_part_file_that_is_still_in_place_is_claimed_and_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("track.flac.part");
        fs::write(&part, b"stale").unwrap();
        let file = OpenOptions::new().write(true).open(&part).unwrap();

        assert!(
            claim(file, &part, &dir.path().join("track.flac"))
                .unwrap()
                .is_some()
        );
        assert_eq!(fs::read(&part).unwrap(), b"");
    }

    #[cfg(unix)]
    #[test]
    fn a_part_file_that_cannot_be_removed_stays_locked_and_is_emptied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("music");
        fs::create_dir(&folder).unwrap();
        let target = folder.join("track.flac");
        let part = part_path(&target);
        let mut sink = FileSink::new(&target);
        sink.write(b"from the first route").unwrap();

        // A read-only folder: the part file can't be removed.
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        let discarded = sink.discard();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        if discarded.is_ok() {
            // Running as root, which ignores folder permissions: nothing to check here.
            return;
        }

        assert_eq!(fs::read(&part).unwrap(), b"", "the old bytes were kept");
        let other = OpenOptions::new().write(true).open(&part).unwrap();
        assert!(
            matches!(other.try_lock(), Err(TryLockError::WouldBlock)),
            "the lock was let go"
        );
        drop(other);
        drop(sink);
        assert!(!part.exists(), "Drop removed it once it could");
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_part_file_that_cannot_be_read_is_still_overwritten() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let part = part_path(&target);
        fs::write(&part, b"left by a crash").unwrap();
        fs::set_permissions(&part, fs::Permissions::from_mode(0o200)).unwrap();

        let mut sink = FileSink::new(&target);
        sink.write(b"the new track").unwrap();
        sink.commit().unwrap();

        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"the new track");
    }

    #[test]
    fn a_sink_that_discarded_its_bytes_has_nothing_to_commit() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let mut sink = FileSink::new(&target);
        sink.write(b"from the first route").unwrap();
        sink.discard().unwrap();

        assert_eq!(
            sink.commit().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(!target.exists());
    }

    #[test]
    fn committing_under_a_part_file_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let other = dir.path().join("other.flac.part");
        let mut sink = FileSink::new(&target);
        sink.write(b"bytes").unwrap();

        let error = sink.commit_to(&other).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!other.exists());
        assert!(
            !part_path(&target).exists(),
            "dropping the sink removed its part file"
        );
    }

    #[test]
    fn a_target_named_like_a_part_file_is_refused() {
        // Otherwise a sink for `track.flac.part` could replace the part file of a sink for
        // `track.flac` and have its bytes published under the other name.
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "track.flac.part",
            "track.flac.PART",
            "track.flac.part.",
            "track.flac.part ",
            "track.flac.part. .",
        ] {
            let target = dir.path().join(name);
            let mut sink = FileSink::new(&target);
            let error = sink.write(b"bytes").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name}");
            assert!(!part_path(&target).exists());
        }
    }

    #[test]
    fn a_name_windows_would_read_as_a_part_file_leaves_that_part_file_alone() {
        // On Windows `track.flac.part.` and `track.flac.part ` open `track.flac.part`, the
        // part file of the sink for `track.flac`. Refusing them keeps that file whole.
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let mut sink = FileSink::new(&target);
        sink.write(b"first half ").unwrap();
        for name in ["track.flac.part.", "track.flac.part "] {
            let mut other = FileSink::new(dir.path().join(name));
            let error = other.write(b"other bytes").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
            drop(other);
        }
        sink.write(b"second half").unwrap();
        sink.commit().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first half second half");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn names_that_only_look_like_part_files_are_allowed() {
        for name in [
            "track.part.flac",
            "part",
            ".part",
            "track.flac.parts",
            "partial.flac",
        ] {
            assert!(refuse_bad_target(Path::new(name)).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_part_file_that_is_a_hard_link_to_the_saved_track_leaves_the_track_alone() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        fs::write(&target, b"the saved track").unwrap();
        fs::hard_link(&target, part_path(&target)).unwrap();
        let mut sink = FileSink::new(&target);
        let error = sink.write(b"new bytes").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        drop(sink);
        assert_eq!(fs::read(&target).unwrap(), b"the saved track");
        assert!(
            part_path(&target).exists(),
            "the link is not ours to remove"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_part_file_that_is_a_symlink_leaves_what_it_points_to_alone() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let other = dir.path().join("other.flac");
        fs::write(&target, b"the saved track").unwrap();
        fs::write(&other, b"another track").unwrap();
        for points_to in [&target, &other] {
            let part = part_path(&target);
            let _ = fs::remove_file(&part);
            std::os::unix::fs::symlink(points_to, &part).unwrap();
            let mut sink = FileSink::new(&target);
            let error = sink.write(b"new bytes").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            drop(sink);
            assert!(
                fs::symlink_metadata(&part)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
        assert_eq!(fs::read(&target).unwrap(), b"the saved track");
        assert_eq!(fs::read(&other).unwrap(), b"another track");
    }

    #[test]
    fn a_sink_whose_write_failed_refuses_to_commit_until_it_discards() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let mut sink = FileSink::new(&target);
        sink.write(b"first half").unwrap();
        sink.write_failed = true; // as if the next write had failed partway
        let error = sink.commit().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(!target.exists());
        assert!(
            !part_path(&target).exists(),
            "dropping the sink still removes it"
        );

        let mut sink = FileSink::new(&target);
        sink.write(b"bad").unwrap();
        sink.write_failed = true;
        sink.discard().unwrap();
        sink.write(b"whole track").unwrap();
        sink.commit().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"whole track");
    }

    #[test]
    fn a_target_with_no_file_name_is_refused_and_leaves_a_saved_part_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        // A track really saved as `.part` sits where these targets would put their part file.
        let saved = dir.path().join(".part");
        fs::write(&saved, b"a saved track").unwrap();
        let mut folder = dir.path().as_os_str().to_owned();
        folder.push(std::path::MAIN_SEPARATOR_STR);
        let mut dot = dir.path().as_os_str().to_owned();
        dot.push(std::path::MAIN_SEPARATOR_STR);
        dot.push(".");
        // `<dir>/.` would put its part file at `<dir>/..part`.
        let near = dir.path().join("..part");
        fs::write(&near, b"another saved track").unwrap();
        let targets = [
            PathBuf::from(folder),
            PathBuf::new(),
            dir.path().join(".."),
            PathBuf::from(dot),
        ];
        for target in targets {
            let mut sink = FileSink::new(&target);
            let error = sink.write(b"new bytes").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{target:?}");
            drop(sink);
        }
        assert_eq!(fs::read(&saved).unwrap(), b"a saved track");
        assert_eq!(fs::read(&near).unwrap(), b"another saved track");
    }

    #[cfg(unix)]
    #[test]
    fn a_part_entry_that_is_a_fifo_is_refused_instead_of_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("track.flac");
        let made = std::process::Command::new("mkfifo")
            .arg(part_path(&target))
            .status()
            .unwrap();
        assert!(made.success());
        let mut sink = FileSink::new(&target);
        let error = sink.write(b"bytes").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
