//! The file sink (R-18): a download is written under a temporary name and appears under its
//! final name only once it is complete, so a failed or interrupted download never leaves a
//! broken file where a good one is expected.

use crate::{DownloadError, Downloaded, MediaFetcher, Sink, download_track};
use audyne_plugin_api::{Quality, ServiceSession};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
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
/// The part file is created on the first write, replacing any left by an earlier run.
/// [`discard`](Sink::discard) removes it, and so does dropping the sink without committing,
/// which covers a download that stops partway for any reason.
pub struct FileSink {
    target: PathBuf,
    part: PathBuf,
    file: Option<BufWriter<File>>,
    /// The part file is on disk and is this sink's to remove. Kept apart from `file`, so a
    /// commit that fails after closing the file still removes it.
    part_on_disk: bool,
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
        }
    }

    /// Flush the part file to disk and rename it to the final name, replacing a file
    /// already there. Returns the final path.
    ///
    /// Committing a sink nothing was written to is an error: an empty file is never a
    /// track, and no file is created.
    pub fn commit(self) -> io::Result<PathBuf> {
        let target = self.target.clone();
        self.commit_to(target)
    }

    /// Like [`commit`](Self::commit), but under another name in place of the one the sink
    /// was made with. A caller uses this when the name depends on what was served, such
    /// as the file extension of the format the route delivered.
    pub fn commit_to(mut self, target: impl Into<PathBuf>) -> io::Result<PathBuf> {
        let target = target.into();
        let Some(file) = self.file.take() else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the download wrote no bytes",
            ));
        };
        // Flush and sync before the rename, so the final name never points at bytes that are
        // still only in memory. If any step fails, dropping `self` removes the part file.
        let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&self.part, &target)?;
        self.part_on_disk = false;
        Ok(target)
    }

    fn remove_part(&mut self) -> io::Result<()> {
        // Close the file first: Windows will not remove a file that is still open.
        self.file = None;
        if !self.part_on_disk {
            return Ok(());
        }
        match fs::remove_file(&self.part) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => {
                self.part_on_disk = false;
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
            Some(file) => file,
            None => {
                let created = File::create(&self.part)?;
                self.part_on_disk = true;
                self.file.insert(BufWriter::new(created))
            }
        };
        file.write_all(bytes)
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

/// Download one track and save it as `target`, through a [`FileSink`].
///
/// The file appears under `target` only when every byte has arrived and the plan's decryptor
/// has finished. On any error no file is left under `target` or as `<target>.part`.
pub async fn download_to_file(
    session: &dyn ServiceSession,
    fetcher: &dyn MediaFetcher,
    track_id: &str,
    max_quality: Quality,
    target: &Path,
) -> Result<Downloaded, DownloadError> {
    let mut sink = FileSink::new(target);
    let done = download_track(session, fetcher, track_id, max_quality, &mut sink).await?;
    sink.commit().map_err(|source| DownloadError::Sink {
        source,
        attempts: Vec::new(),
    })?;
    Ok(done)
}
