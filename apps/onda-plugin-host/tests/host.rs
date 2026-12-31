// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use onda_clap::{Activation, Event, Instance, Library};
use onda_plugins::{describe, scan, scan_cached};

const GAIN: &str = "dev.getnodalia.test.gain";
const TONE: &str = "dev.getnodalia.test.tone";

/// A test plug-in Cargo built as an example of this package.
fn example(name: &str) -> PathBuf {
    let file = format!(
        "{}{name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    // Cargo puts examples beside the package's own binary, in `examples`.
    host().parent().unwrap().join("examples").join(file)
}

fn host() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_onda-plugin-host"))
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("onda-clap-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn running(library: &Library, id: &str) -> Instance {
    let mut plugin = Instance::create(library, id).unwrap();
    plugin
        .activate(Activation {
            sample_rate: 48_000.0,
            max_frames: 64,
        })
        .unwrap();
    plugin
}

#[test]
fn a_parameter_change_takes_effect_at_its_sample_and_is_saved() {
    let library = Library::open(&example("testplugin")).unwrap();
    let mut plugin = running(&library, GAIN);
    assert_eq!(plugin.ports().inputs, [2]);
    let params = plugin.params();
    assert_eq!((params[0].name.as_str(), params[0].max), ("Gain", 2.0));
    assert_eq!(plugin.text(7, 0.5).as_deref(), Some("x0.50"));
    let input = vec![vec![1.0f32; 64]; 2];
    let mut output = vec![Vec::new(); 2];
    let change = Event::Param {
        time: 32,
        id: 7,
        value: 0.25,
    };
    plugin
        .process(64, &input, &mut output, &[change], 0)
        .unwrap();
    assert_eq!((output[1][31], output[1][32]), (1.0, 0.25));

    let state = plugin.save_state().unwrap();
    let mut other = running(&library, GAIN);
    other.load_state(&state).unwrap();
    assert_eq!(other.value(7), Some(0.25));
    assert!(other.load_state(&[1, 2]).is_err());
}

#[test]
fn notes_reach_an_instrument() {
    let library = Library::open(&example("testplugin")).unwrap();
    let mut plugin = running(&library, TONE);
    assert_eq!(plugin.ports().note_inputs, 1);
    let events = [
        Event::NoteOff {
            time: 20,
            key: 60,
            velocity: 0.0,
        },
        Event::NoteOn {
            time: 10,
            key: 60,
            velocity: 0.5,
        },
    ];
    let mut output = vec![Vec::new(); 2];
    plugin.process(32, &[], &mut output, &events, 0).unwrap();
    assert_eq!(&output[0][9..11], [0.0, 0.5]);
    assert_eq!(&output[0][19..21], [0.5, 0.0]);
}

#[test]
fn wrong_blocks_are_refused() {
    let library = Library::open(&example("testplugin")).unwrap();
    let mut plugin = running(&library, GAIN);
    let mut output = vec![Vec::new(); 2];
    let short = vec![vec![0.0f32; 8]; 2];
    assert!(plugin.process(64, &short, &mut output, &[], 0).is_err());
    assert!(plugin.process(65, &short, &mut output, &[], 0).is_err());
    assert!(plugin.process(8, &[], &mut output, &[], 0).is_err());
    assert!(Instance::create(&library, "no.such.plugin").is_err());
}

#[test]
fn a_scan_reads_what_it_can_and_reports_what_it_cannot() {
    let folder = Folder::new("scan");
    std::fs::copy(example("testplugin"), folder.0.join("good.clap")).unwrap();
    std::fs::copy(example("crashplugin"), folder.0.join("crash.clap")).unwrap();
    std::fs::write(folder.0.join("text.clap"), "not a library").unwrap();
    let found = scan(host(), std::slice::from_ref(&folder.0));
    let names: Vec<&str> = found.plugins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Test Gain", "Test Tone"]);
    assert!(!found.plugins[0].instrument() && found.plugins[1].instrument());
    assert_eq!(found.plugins[0].params.len(), 1);
    let failed: Vec<String> = found
        .failures
        .iter()
        .map(|f| f.file.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(failed, ["crash.clap", "text.clap"]);
    assert!(found.failures[0].reason.contains("crashed"), "{found:?}");
}

#[test]
fn an_unchanged_file_is_not_asked_again() {
    let folder = Folder::new("cached");
    let good = folder.0.join("good.clap");
    std::fs::copy(example("testplugin"), &good).unwrap();
    std::fs::copy(example("crashplugin"), folder.0.join("crash.clap")).unwrap();
    let cache = folder.0.join("kept.json");
    let search = |afresh| scan_cached(host(), std::slice::from_ref(&folder.0), &cache, afresh);
    let first = search(false);
    assert_eq!(first, scan(host(), std::slice::from_ref(&folder.0)));

    // Only the cache knows this name, so seeing it means no file was asked.
    let kept = std::fs::read_to_string(&cache).unwrap();
    std::fs::write(&cache, kept.replace("Test Gain", "Kept Gain")).unwrap();
    let second = search(false);
    assert_eq!(second.plugins[0].name, "Kept Gain");
    assert_eq!(second.failures, first.failures);

    assert_eq!(search(true), first, "asking afresh believes nothing");

    let kept = std::fs::read_to_string(&cache).unwrap();
    std::fs::write(&cache, kept.replace("Test Gain", "Kept Gain")).unwrap();
    let file = std::fs::File::options().write(true).open(&good).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1))
        .unwrap();
    drop(file);
    assert_eq!(search(false), first, "a replaced file is asked again");
}

#[test]
fn a_host_that_does_not_answer_is_stopped() {
    let error = describe(
        Path::new("sleep"),
        Path::new("5"),
        Duration::from_millis(50),
    )
    .unwrap_err();
    // `sleep describe 5` fails at once on some systems; either way there is no report.
    assert!(
        error.contains("in time") || error.contains("crashed"),
        "{error}"
    );
}
