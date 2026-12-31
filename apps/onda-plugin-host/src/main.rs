// SPDX-License-Identifier: MIT OR Apache-2.0
//! The process that loads third-party plug-ins, so that they cannot take Onda down with them.

#![forbid(unsafe_code)]

mod run;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use onda_clap::{Activation, Instance, Library};
use onda_plugins::{FileReport, ParamReport, PluginReport, REPORT_PREFIX};

const RATE: f64 = 48_000.0;
const BLOCK: u32 = 512;

fn report(library: &Library, file: &Path, id: &str) -> Result<PluginReport, String> {
    let mut plugin = Instance::create(library, id).map_err(|e| e.to_string())?;
    plugin
        .activate(Activation {
            sample_rate: RATE,
            max_frames: BLOCK,
        })
        .map_err(|e| format!("{id}: {e}"))?;
    let d = plugin.descriptor().clone();
    let ports = plugin.ports().clone();
    let params = plugin
        .params()
        .into_iter()
        .filter(|p| !p.hidden && !p.readonly)
        .map(|p| ParamReport {
            id: p.id,
            name: p.name,
            module: p.module,
            min: p.min,
            max: p.max,
            default: p.default,
            stepped: p.stepped,
            automatable: p.automatable,
        })
        .collect();
    Ok(PluginReport {
        file: file.to_path_buf(),
        id: d.id,
        name: d.name,
        vendor: d.vendor,
        version: d.version,
        description: d.description,
        features: d.features,
        audio_inputs: ports.inputs,
        audio_outputs: ports.outputs,
        note_inputs: ports.note_inputs,
        latency: plugin.latency(),
        params,
    })
}

fn describe(file: &Path) -> Result<(), String> {
    let library = Library::open(file).map_err(|e| e.to_string())?;
    let mut answer = FileReport::default();
    for d in library.descriptors() {
        match report(&library, file, &d.id) {
            Ok(plugin) => answer.plugins.push(plugin),
            Err(e) => answer.errors.push(e),
        }
    }
    let json = serde_json::to_string(&answer).map_err(|e| e.to_string())?;
    // On a line of its own, whatever the plug-in printed before.
    writeln!(std::io::stdout(), "\n{REPORT_PREFIX}{json}").map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let verb = args.next();
    let file = args.next();
    if verb.as_deref() == Some("run".as_ref()) {
        let port = file.and_then(|p| p.to_str().and_then(|p| p.parse().ok()));
        return match port.ok_or_else(|| "no port".to_owned()).and_then(run::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "{e}");
                ExitCode::FAILURE
            }
        };
    }
    let file = file.map(PathBuf::from);
    let result = match (verb.as_deref().and_then(|v| v.to_str()), file) {
        (Some("describe"), Some(file)) => describe(&file),
        _ => Err("usage: onda-plugin-host describe <file.clap> | run <port>".to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "{e}");
            // A file that cannot be loaded is an answer too.
            let failed = FileReport {
                plugins: Vec::new(),
                errors: vec![e],
            };
            if let Ok(json) = serde_json::to_string(&failed) {
                let _ = writeln!(std::io::stdout(), "\n{REPORT_PREFIX}{json}");
            }
            ExitCode::FAILURE
        }
    }
}
