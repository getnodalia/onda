// SPDX-License-Identifier: MIT OR Apache-2.0
//! The project file: versioned JSON (`docs/project-format.md`).

use crate::{Invalid, Project};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "onda-project";
/// The extension of project files: the first three letters of the app's name.
pub const EXTENSION: &str = "ond";
/// 2 added the output format and the surround positions; version 1 files open as stereo.
pub const FORMAT_VERSION: u32 = 2;
/// Largest project file read.
pub const MAX_PROJECT_BYTES: usize = 64 << 20;

#[derive(Serialize)]
struct Out<'a> {
    format: &'a str,
    version: u32,
    project: &'a Project,
}

#[derive(Deserialize)]
struct Header {
    format: String,
    version: u32,
}

#[derive(Deserialize)]
struct In {
    project: Project,
}

pub fn to_json(project: &Project) -> Result<String, Invalid> {
    serde_json::to_string_pretty(&Out {
        format: FORMAT,
        version: FORMAT_VERSION,
        project,
    })
    .map_err(|e| Invalid(e.to_string()))
}

/// Read and check a project file.
pub fn from_json(text: &str) -> Result<Project, Invalid> {
    if text.len() > MAX_PROJECT_BYTES {
        return Err(Invalid("the project file is too large".into()));
    }
    let header: Header =
        serde_json::from_str(text).map_err(|e| Invalid(format!("not an Onda project: {e}")))?;
    if header.format != FORMAT {
        return Err(Invalid("not an Onda project".into()));
    }
    if header.version > FORMAT_VERSION {
        return Err(Invalid(format!(
            "made by a newer Onda (format {}); update Onda to open it",
            header.version
        )));
    }
    let file: In =
        serde_json::from_str(text).map_err(|e| Invalid(format!("damaged project: {e}")))?;
    file.project.validate()?;
    Ok(file.project)
}
