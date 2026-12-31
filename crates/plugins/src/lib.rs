// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finding third-party plug-ins and asking the plug-in host process about them.
//!
//! No plug-in code is loaded here: `onda-plugin-host` does that in a process of its own, so a
//! plug-in that crashes or hangs costs one report, or one bypassed effect, not the application.

#![forbid(unsafe_code)]

mod client;
pub mod protocol;
mod queue;
mod rack;

pub use client::{Client, hex};
pub use rack::{LEAD, Rack, Scanned};

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// Ask the host process what one file holds.
pub fn describe(host: &Path, file: &Path, timeout: Duration) -> Result<FileReport, String> {
    let mut child = Command::new(host)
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
                return Err("the plug-in did not answer in time".to_owned());
            }
            Err(e) => return Err(e.to_string()),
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
        Some(json) => serde_json::from_str(json).map_err(|e| format!("unreadable answer: {e}")),
        None => Err(format!("the plug-in crashed the host ({status})")),
    }
}

/// Describe every plug-in file under `dirs`.
pub fn scan(host: &Path, dirs: &[PathBuf]) -> Scan {
    let mut result = Scan::default();
    for file in find_files(dirs) {
        let mut fail = |reason: String| {
            result.failures.push(Failure {
                file: file.clone(),
                reason,
            });
        };
        match describe(host, &file, TIMEOUT) {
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
