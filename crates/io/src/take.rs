// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file a take is written to while it is recorded, on a thread of its own so that a stalled
//! window loses nothing. The file stays locked until the take ends, which tells another Onda that
//! it is still in use.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use onda_media::{MediaError, WavWriter};

use crate::{IoError, Ring};

/// How often what arrived is written out, and how often the disk is asked to keep it.
const PAUSE: Duration = Duration::from_millis(20);
const SYNC: Duration = Duration::from_secs(5);

/// A take being written from a [`Ring`] to a new WAV file.
#[derive(Debug)]
pub struct TakeFile {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    error: Arc<OnceLock<String>>,
    thread: Option<JoinHandle<()>>,
}

impl TakeFile {
    /// Create `path`, which must not exist, and write to it what arrives in `ring`.
    pub fn start(
        path: &Path,
        ring: Arc<Ring>,
        rate: u32,
        channels: usize,
    ) -> Result<Self, IoError> {
        let fail = |e: MediaError| IoError(format!("the take cannot be written: {e}"));
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| fail(e.into()))?;
        // Where the file system has no locks the take is still recorded.
        let _ = file.try_lock();
        let sync = file.try_clone().map_err(|e| fail(e.into()))?;
        let mut writer = WavWriter::new(file, rate, channels).map_err(fail)?;
        let stop = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        let error = Arc::new(OnceLock::new());
        let (stopped, written, failed) = (stop.clone(), frames.clone(), error.clone());
        let thread = std::thread::Builder::new()
            .name("onda-take".into())
            .spawn(move || {
                let mut scratch = Vec::new();
                let mut synced = Instant::now();
                loop {
                    let last = stopped.load(Ordering::Acquire);
                    scratch.clear();
                    ring.pop_frames(channels, &mut scratch);
                    let result = writer.push(&scratch);
                    written.store(writer.frames(), Ordering::Relaxed);
                    if let Err(e) = result {
                        let _ = failed.set(e.to_string());
                        break;
                    }
                    if last {
                        break;
                    }
                    if synced.elapsed() >= SYNC {
                        synced = Instant::now();
                        // A disk that cannot sync still holds the writes.
                        let _ = sync.sync_data();
                    }
                    std::thread::sleep(PAUSE);
                }
                let _ = sync.sync_data();
            })
            .map_err(|e| fail(e.into()))?;
        Ok(Self {
            path: path.to_path_buf(),
            stop,
            frames,
            error,
            thread: Some(thread),
        })
    }

    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Why nothing more is being written, if the take has stopped by itself.
    pub fn error(&self) -> Option<&str> {
        self.error.get().map(String::as_str)
    }

    /// Write what is still queued and close the file. Call once nothing more will arrive.
    pub fn finish(mut self) -> (PathBuf, Option<String>) {
        self.halt();
        (
            std::mem::take(&mut self.path),
            self.error().map(str::to_owned),
        )
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            let _ = self.error.set("the take writer stopped".into());
        }
    }
}

impl Drop for TakeFile {
    fn drop(&mut self) {
        self.halt();
    }
}

/// The takes in `folder` that no running Onda is recording: each was cut short and never reached
/// a project. Oldest name first.
pub fn leftover_takes(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut takes: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "wav") && p.is_file())
        .filter(|p| {
            !matches!(
                File::open(p).map(|f| f.try_lock()),
                Ok(Err(std::fs::TryLockError::WouldBlock))
            )
        })
        .collect();
    takes.sort();
    takes
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::{TakeFile, leftover_takes};
    use crate::Ring;

    #[test]
    fn a_take_reaches_the_disk_while_it_is_recorded() {
        let folder = std::env::temp_dir().join(format!("onda-take-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("take.wav");
        let ring = Arc::new(Ring::new(64));
        let take = TakeFile::start(&path, ring.clone(), 48_000, 2).unwrap();
        ring.push_frame(&[0.5, -0.5]);
        // The header alone is 56 bytes; the frame follows without the take being finished.
        let waited = Instant::now();
        while std::fs::metadata(&path).unwrap().len() < 64 {
            assert!(waited.elapsed() < Duration::from_secs(5), "nothing written");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            leftover_takes(&folder).is_empty(),
            "a take being recorded is not left over"
        );
        ring.push_frame(&[0.25, -0.25]);
        let (done, error) = take.finish();
        assert_eq!(error, None);
        let (audio, _) = onda_media::read_file(&done).unwrap();
        assert_eq!(audio.channels, [vec![0.5, 0.25], vec![-0.5, -0.25]]);
        assert_eq!(leftover_takes(&folder), [done]);
        // Never over an existing recording.
        assert!(TakeFile::start(&path, ring, 48_000, 2).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
