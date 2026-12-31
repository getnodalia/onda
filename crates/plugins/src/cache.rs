// SPDX-License-Identifier: MIT OR Apache-2.0
//! What each plug-in file said about itself last time, so that a start only asks the files that are
//! new or have changed. The host program's own stamp is kept too: another build of it is another
//! opinion, and every file is asked again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::FileReport;

/// The most a cache file may weigh before it is ignored.
const MAX_CACHE: u64 = 64 << 20;
/// How deep a plug-in that is a folder (a macOS bundle) is looked into.
const MAX_DEPTH: usize = 4;

/// Enough of a file's state to notice that it was replaced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    bytes: u64,
    /// Nanoseconds after 1970 of the latest change.
    modified: u64,
}

impl Stamp {
    /// The stamp of a file, or of everything in a folder. Nothing when it cannot be read.
    pub fn of(path: &Path) -> Option<Self> {
        let mut stamp = Self::default();
        stamp.add(path, 0)?;
        Some(stamp)
    }

    fn add(&mut self, path: &Path, depth: usize) -> Option<()> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        self.modified = self.modified.max(modified);
        if !meta.is_dir() {
            self.bytes = self.bytes.saturating_add(meta.len());
        } else if depth < MAX_DEPTH {
            for entry in std::fs::read_dir(path).ok()?.flatten() {
                // A broken link inside a bundle changes nothing about the plug-in.
                let _ = self.add(&entry.path(), depth + 1);
            }
        }
        Some(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    file: PathBuf,
    stamp: Stamp,
    answer: Result<FileReport, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    host: Stamp,
    files: Vec<Entry>,
}

/// The answers kept from earlier searches.
#[derive(Default)]
pub(crate) struct Cache {
    host: Stamp,
    files: BTreeMap<PathBuf, Entry>,
    changed: bool,
}

impl Cache {
    /// Read the cache at `path` for this host program. A missing, unreadable or outdated file is an
    /// empty cache.
    pub fn open(path: &Path, host: Stamp) -> Self {
        let stored: Stored = std::fs::metadata(path)
            .ok()
            .filter(|m| m.len() <= MAX_CACHE)
            .and_then(|_| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let files = if stored.host == host {
            stored
                .files
                .into_iter()
                .map(|e| (e.file.clone(), e))
                .collect()
        } else {
            BTreeMap::new()
        };
        Self {
            host,
            files,
            changed: false,
        }
    }

    /// What `file` answered when it was as it is now.
    pub fn get(&self, file: &Path, stamp: Stamp) -> Option<&Result<FileReport, String>> {
        self.files
            .get(file)
            .filter(|e| e.stamp == stamp)
            .map(|e| &e.answer)
    }

    pub fn put(&mut self, file: &Path, stamp: Stamp, answer: Result<FileReport, String>) {
        // A path that is not text cannot be written down.
        if file.to_str().is_some() {
            let entry = Entry {
                file: file.to_owned(),
                stamp,
                answer,
            };
            self.changed |= self.files.insert(file.to_owned(), entry.clone()) != Some(entry);
        }
    }

    pub fn forget(&mut self, file: &Path) {
        self.changed |= self.files.remove(file).is_some();
    }

    /// Write the cache back, if it has something new. Files that are gone are dropped.
    pub fn save(mut self, path: &Path) -> std::io::Result<()> {
        let before = self.files.len();
        self.files.retain(|file, _| file.exists());
        if !self.changed && before == self.files.len() {
            return Ok(());
        }
        let stored = Stored {
            host: self.host,
            files: self.files.into_values().collect(),
        };
        let bytes = serde_json::to_vec(&stored)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Written whole and then renamed, so that a reader never sees half of it.
        let draft = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&draft, bytes)?;
        std::fs::rename(&draft, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&draft);
        })
    }
}

/// Where this computer keeps the cache.
pub fn cache_path() -> Option<PathBuf> {
    let env = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(target_os = "windows") {
        env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Caches"))
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))
    };
    Some(base?.join("onda").join("plugins.json"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onda-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_answer_is_believed_only_for_the_same_file_and_host() {
        let dir = folder("same");
        let file = dir.join("a.clap");
        std::fs::write(&file, b"one").unwrap();
        let store = dir.join("kept").join("plugins.json");
        let host = Stamp {
            bytes: 1,
            modified: 1,
        };

        let mut cache = Cache::open(&store, host);
        let stamp = Stamp::of(&file).unwrap();
        cache.put(&file, stamp, Err("crashed".into()));
        cache.save(&store).unwrap();

        let cache = Cache::open(&store, host);
        assert_eq!(cache.get(&file, stamp), Some(&Err("crashed".into())));
        std::fs::write(&file, b"longer").unwrap();
        assert_eq!(cache.get(&file, Stamp::of(&file).unwrap()), None);
        let other = Stamp {
            bytes: 2,
            modified: 1,
        };
        assert_eq!(Cache::open(&store, other).get(&file, stamp), None);

        std::fs::write(&store, b"not json").unwrap();
        assert_eq!(Cache::open(&store, host).get(&file, stamp), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bundle_changes_when_something_inside_it_does() {
        let dir = folder("bundle");
        let inner = dir.join("b.clap").join("Contents");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("binary"), b"one").unwrap();
        let before = Stamp::of(&dir.join("b.clap")).unwrap();
        std::fs::write(inner.join("binary"), b"longer").unwrap();
        assert_ne!(Stamp::of(&dir.join("b.clap")).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
