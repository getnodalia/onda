// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finding third-party plug-ins and asking the plug-in host process about them.
//!
//! No plug-in code is loaded here: `onda-plugin-host` does that in a process of its own, so a
//! plug-in that crashes or hangs costs one report, or one bypassed effect, not the application.

#![forbid(unsafe_code)]

mod cache;
mod client;
pub mod protocol;
mod queue;
mod rack;

pub use cache::cache_path;
pub use client::{Client, hex};
pub use rack::{LEAD, Rack, Scanned};

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// What the host writes before its answer, so that lines a plug-in prints are not mistaken for it.
pub const REPORT_PREFIX: &str = "onda-report:";
/// How long a file may take to describe itself.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The most output read from the host process.
const MAX_OUTPUT: u64 = 32 << 20;
/// How deep plug-in folders are searched.
const MAX_DEPTH: usize = 4;
/// The most plug-in files in one scan.
const MAX_FILES: usize = 4096;
/// The most host processes asking at once.
const MAX_HOSTS: usize = 8;

/// A parameter of a plug-in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamReport {
    pub id: u32,
    pub name: String,
    pub module: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub stepped: bool,
    pub automatable: bool,
}

/// A plug-in found in a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginReport {
    pub file: PathBuf,
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub description: String,
    pub features: Vec<String>,
    /// Channels of each audio input and output port.
    pub audio_inputs: Vec<u32>,
    pub audio_outputs: Vec<u32>,
    pub note_inputs: u32,
    /// Added delay in samples at 48 kHz.
    pub latency: u32,
    pub params: Vec<ParamReport>,
}

impl PluginReport {
    pub fn instrument(&self) -> bool {
        self.features.iter().any(|f| f == "instrument")
    }
}

/// The host's answer about one file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileReport {
    pub plugins: Vec<PluginReport>,
    /// Plug-ins of the file that could not be created.
    pub errors: Vec<String>,
}

/// A file or plug-in that could not be used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub file: PathBuf,
    pub reason: String,
}

/// Everything a scan found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scan {
    pub plugins: Vec<PluginReport>,
    pub failures: Vec<Failure>,
}

/// The folders CLAP names for this system, after those in `CLAP_PATH`.
pub fn search_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::env::var_os("CLAP_PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let env = |key: &str| std::env::var_os(key).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(home) = env("HOME") {
            paths.push(home.join("Library/Audio/Plug-Ins/CLAP"));
        }
        paths.push(PathBuf::from("/Library/Audio/Plug-Ins/CLAP"));
    } else if cfg!(windows) {
        if let Some(local) = env("LOCALAPPDATA") {
            paths.push(local.join("Programs").join("Common").join("CLAP"));
        }
        if let Some(common) = env("COMMONPROGRAMFILES") {
            paths.push(common.join("CLAP"));
        }
    } else {
        if let Some(home) = env("HOME") {
            paths.push(home.join(".clap"));
        }
        paths.push(PathBuf::from("/usr/lib/clap"));
        paths.push(PathBuf::from("/usr/local/lib/clap"));
    }
    paths.retain(|p| !p.as_os_str().is_empty());
    paths
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
        {
            found.push(path);
        } else if depth < MAX_DEPTH && path.is_dir() {
            walk(&path, depth + 1, found);
        }
    }
}

/// The `.clap` files under some folders, sorted and without repeats.
pub fn find_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        walk(dir, 0, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// The plug-in host that belongs to this program: `ONDA_PLUGIN_HOST`, or the one installed beside it.
pub fn host_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ONDA_PLUGIN_HOST") {
        return Some(PathBuf::from(path));
    }
    let name = format!("onda-plugin-host{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

/// A command for the host. The host is a console program and the app is not, so on Windows it would
/// otherwise open a console window each time it starts.
pub(crate) fn host_command(host: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(host);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Why a file could not be described.
struct Problem {
    reason: String,
    /// Whether asking the same file again would end the same way.
    lasting: bool,
}

impl From<String> for Problem {
    fn from(reason: String) -> Self {
        Self {
            reason,
            lasting: false,
        }
    }
}

/// Ask the host process what one file holds.
pub fn describe(host: &Path, file: &Path, timeout: Duration) -> Result<FileReport, String> {
    ask(host, file, timeout).map_err(|p| p.reason)
}

fn ask(host: &Path, file: &Path, timeout: Duration) -> Result<FileReport, Problem> {
    let mut child = host_command(host)
        .arg("describe")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("the plug-in host could not start: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "the plug-in host has no output".to_owned())?;
    // Read while waiting: a full pipe would stall the host.
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut output);
        let _ = send.send(output);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the plug-in did not answer in time".to_owned().into());
            }
            Err(e) => return Err(e.to_string().into()),
        }
    };
    // A plug-in may leave a process of its own holding the pipe open.
    let output = receive
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "the plug-in host's answer never ended".to_owned())?;
    let text = String::from_utf8_lossy(&output);
    let answer = text
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(REPORT_PREFIX));
    match answer {
        Some(json) => {
            serde_json::from_str(json).map_err(|e| format!("unreadable answer: {e}").into())
        }
        None => Err(Problem {
            reason: format!("the plug-in crashed the host ({status})"),
            lasting: true,
        }),
    }
}

/// Describe every plug-in file under `dirs`, asking each one.
pub fn scan(host: &Path, dirs: &[PathBuf]) -> Scan {
    let answers = describe_all(host, &find_files(dirs));
    gather(
        answers
            .into_iter()
            .map(|(file, answer)| (file, answer.map_err(|p| p.reason)))
            .collect(),
    )
}

/// Like [`scan`], but a file that has not changed since the last search answers from the cache at
/// `cache`, which is then updated. With `afresh`, every file is asked again.
pub fn scan_cached(host: &Path, dirs: &[PathBuf], cache: &Path, afresh: bool) -> Scan {
    let Some(host_stamp) = cache::Stamp::of(host) else {
        return scan(host, dirs);
    };
    let mut kept = cache::Cache::open(cache, host_stamp);
    let files = find_files(dirs);
    let mut answers: Vec<Option<Result<FileReport, String>>> = vec![None; files.len()];
    let mut stamps = Vec::with_capacity(files.len());
    let mut unknown = Vec::new();
    for (file, answer) in files.iter().zip(&mut answers) {
        let stamp = cache::Stamp::of(file);
        stamps.push(stamp);
        *answer = stamp
            .filter(|_| !afresh)
            .and_then(|s| kept.get(file, s).cloned());
        if answer.is_none() {
            unknown.push(file.clone());
        }
    }
    let mut asked = describe_all(host, &unknown).into_iter();
    for ((file, answer), stamp) in files.iter().zip(&mut answers).zip(stamps) {
        if answer.is_some() {
            continue;
        }
        let Some((_, found)) = asked.next() else {
            break;
        };
        match (&found, stamp) {
            (Ok(report), Some(stamp)) => kept.put(file, stamp, Ok(report.clone())),
            (Err(problem), Some(stamp)) if problem.lasting => {
                kept.put(file, stamp, Err(problem.reason.clone()));
            }
            _ => kept.forget(file),
        }
        *answer = Some(found.map_err(|p| p.reason));
    }
    // A cache that cannot be written only makes the next start slower.
    let _ = kept.save(cache);
    gather(
        files
            .into_iter()
            .zip(answers.into_iter().flatten())
            .collect(),
    )
}

/// Ask about many files at once, in their order.
fn describe_all(host: &Path, files: &[PathBuf]) -> Vec<(PathBuf, Result<FileReport, Problem>)> {
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(MAX_HOSTS)
        .min(files.len());
    let next = AtomicUsize::new(0);
    let mut found: Vec<(usize, Result<FileReport, Problem>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut answers = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(i) else {
                            return answers;
                        };
                        answers.push((i, ask(host, file, TIMEOUT)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|w| w.join().ok())
            .flatten()
            .collect()
    });
    found.sort_by_key(|(i, _)| *i);
    found
        .into_iter()
        .filter_map(|(i, answer)| Some((files.get(i)?.clone(), answer)))
        .collect()
}

type Answers = Vec<(PathBuf, Result<FileReport, String>)>;

fn gather(answers: Answers) -> Scan {
    let mut result = Scan::default();
    for (file, answer) in answers {
        let mut fail = |reason: String| {
            result.failures.push(Failure {
                file: file.clone(),
                reason,
            });
        };
        match answer {
            Ok(report) => {
                report.errors.into_iter().for_each(&mut fail);
                result.plugins.extend(report.plugins);
            }
            Err(reason) => fail(reason),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_that_do_not_exist_hold_nothing() {
        assert!(find_files(&[PathBuf::from("/nonexistent/clap")]).is_empty());
    }
}
