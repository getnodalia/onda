// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask ci`: the gate CI runs.
//!
//! Steps: fmt, clippy with warnings denied, tests, crate layering, asset attribution, and a
//! `wasm32` check of the crates that hold the engines. Each step can be run on its own.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The crates each crate may depend on. A crate missing here fails the layering check.
const LAYERS: &[(&str, &[&str])] = &[
    ("onda-time", &[]),
    ("onda-notation", &["onda-time"]),
    ("onda-dsp", &[]),
    ("onda-media", &["onda-time"]),
    ("onda-project", &["onda-time"]),
    (
        "onda-engine",
        &["onda-time", "onda-dsp", "onda-media", "onda-project"],
    ),
    (
        "onda-session",
        &[
            "onda-time",
            "onda-dsp",
            "onda-media",
            "onda-project",
            "onda-engine",
            "onda-notation",
        ],
    ),
    ("onda-io", &["onda-media", "onda-engine"]),
    ("onda-assistant", &["onda-session"]),
    ("onda-plugins", &["onda-dsp", "onda-project", "onda-engine"]),
    ("onda-clap", &[]),
    ("onda-plugin-host", &["onda-clap", "onda-plugins"]),
    (
        "onda-ui",
        &[
            "onda-time",
            "onda-dsp",
            "onda-media",
            "onda-project",
            "onda-engine",
            "onda-session",
            "onda-io",
            "onda-notation",
            "onda-assistant",
            "onda-plugins",
        ],
    ),
    ("onda", &["onda-ui"]),
    (
        "onda-cli",
        &[
            "onda-time",
            "onda-dsp",
            "onda-media",
            "onda-project",
            "onda-engine",
            "onda-session",
            "onda-assistant",
            "onda-plugins",
        ],
    ),
    ("xtask", &[]),
];

/// Crates that may use a toolkit, a window or a device.
const DESKTOP: &[&str] = &["onda-io", "onda-ui", "onda"];
const DESKTOP_DEPENDENCIES: &[&str] = &[
    "egui",
    "eframe",
    "winit",
    "rfd",
    "cpal",
    "nodui-kit-core",
    "nodui-kit-egui",
    "nodalia-theme",
    "nodalia-global-menu",
];

/// Crates with no platform code, which must keep building for the web.
const PORTABLE: &[&str] = &[
    "onda-time",
    "onda-dsp",
    "onda-media",
    "onda-project",
    "onda-engine",
    "onda-session",
];

const ASSET_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "svg", "ico", "icns", "ttf", "otf", "woff", "woff2",
    "wav", "aif", "aiff", "flac", "mp3", "ogg", "mid", "midi",
];

fn main() -> ExitCode {
    let step = std::env::args().nth(1).unwrap_or_else(|| "ci".to_owned());
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    match run(&step, &root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(step: &str, root: &Path) -> Result<(), String> {
    match step {
        "ci" => {
            for step in ["fmt", "layers", "assets", "clippy", "test", "wasm"] {
                println!("== {step}");
                run(step, root)?;
            }
            Ok(())
        }
        "fmt" => cargo(root, &["fmt", "--all", "--", "--check"]),
        "clippy" => cargo(
            root,
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ],
        ),
        "test" => cargo(root, &["test", "--workspace", "--locked"]),
        "wasm" => {
            let mut args = vec!["check", "--locked", "--target", "wasm32-unknown-unknown"];
            for name in PORTABLE {
                args.extend(["-p", name]);
            }
            cargo(root, &args)
        }
        "layers" => layers(root),
        "assets" => assets(root),
        other => Err(format!(
            "unknown step '{other}' (ci, fmt, clippy, test, wasm, layers, assets)"
        )),
    }
}

fn cargo(root: &Path, args: &[&str]) -> Result<(), String> {
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(program)
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed", args.join(" ")))
    }
}

/// The package name and the names of its normal and build dependencies.
fn manifest(text: &str) -> (String, Vec<String>) {
    let mut name = String::new();
    let mut dependencies = Vec::new();
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            section = header.trim_end_matches(']');
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if section == "package" && key == "name" {
            value.trim().trim_matches('"').clone_into(&mut name);
        }
        if section.ends_with("dependencies") && !section.ends_with("dev-dependencies") {
            let key = key.split('.').next().unwrap_or(key);
            dependencies.push(key.to_owned());
        }
    }
    (name, dependencies)
}

fn check_layer(name: &str, dependencies: &[String]) -> Result<(), String> {
    let Some((_, allowed)) = LAYERS.iter().find(|(crate_name, _)| *crate_name == name) else {
        return Err(format!("{name} has no row in LAYERS (xtask/src/main.rs)"));
    };
    for dependency in dependencies {
        let dependency = dependency.as_str();
        if dependency.starts_with("onda") && !allowed.contains(&dependency) {
            return Err(format!("{name} must not depend on {dependency}"));
        }
        if DESKTOP_DEPENDENCIES.contains(&dependency) && !DESKTOP.contains(&name) {
            return Err(format!(
                "{name} is below the desktop layer and must not depend on {dependency}"
            ));
        }
    }
    Ok(())
}

fn layers(root: &Path) -> Result<(), String> {
    let mut checked = 0;
    for folder in ["crates", "apps"] {
        let entries = std::fs::read_dir(root.join(folder)).map_err(|e| format!("{folder}: {e}"))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("{folder}: {e}"))?.path();
            let path = path.join("Cargo.toml");
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let (name, dependencies) = manifest(&text);
            check_layer(&name, &dependencies)?;
            checked += 1;
        }
    }
    println!("{checked} crates respect the layers");
    Ok(())
}

fn find_assets(
    folder: &Path,
    root: &Path,
    out: &mut Vec<String>,
    depth: u32,
) -> Result<(), String> {
    if depth > 16 {
        return Err(format!("{} is nested too deeply", folder.display()));
    }
    let entries = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", folder.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if kind.is_dir() {
            if !matches!(file_name.as_ref(), "target" | ".git") {
                find_assets(&path, root, out, depth + 1)?;
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ASSET_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn assets(root: &Path) -> Result<(), String> {
    let index = std::fs::read_to_string(root.join("ATTRIBUTION.md"))
        .map_err(|e| format!("ATTRIBUTION.md: {e}"))?;
    let mut found = Vec::new();
    find_assets(root, root, &mut found, 0)?;
    let missing: Vec<&String> = found
        .iter()
        .filter(|path| !index.contains(&format!("`{path}`")))
        .collect();
    if missing.is_empty() {
        println!("{} assets, all attributed", found.len());
        Ok(())
    } else {
        Err(format!("assets with no row in ATTRIBUTION.md: {missing:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_are_read() {
        let text = "[package]\nname = \"onda-ui\"\n[dependencies]\negui.workspace = true\n\
                    [dev-dependencies]\nonda-cli = \"1\"\n\
                    [target.'cfg(unix)'.dependencies]\nrfd = \"0.17\"\n";
        let (name, dependencies) = manifest(text);
        assert_eq!(name, "onda-ui");
        assert_eq!(dependencies, ["egui", "rfd"]);
    }

    #[test]
    fn layering_is_enforced() {
        let deps = |list: &[&str]| list.iter().map(|d| (*d).to_owned()).collect::<Vec<_>>();
        assert!(check_layer("onda-media", &deps(&["onda-time"])).is_ok());
        assert!(check_layer("onda-time", &deps(&["onda-media"])).is_err());
        assert!(check_layer("onda-engine", &deps(&["egui"])).is_err());
        assert!(check_layer("onda-new", &deps(&[])).is_err());
    }
}
