// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda without a window.

use std::path::Path;
use std::process::ExitCode;

use onda_dsp::resample;
use onda_media::{AudioData, FileFormat, SampleFormat, read_file, write_file};
use onda_session::{COMMANDS, Session};
use serde_json::{Value, json};

const HELP: &str = "\
onda-cli: Onda without a window

  onda-cli demo <project.ond>                 write the demo project
  onda-cli new <project.ond> [sample-rate]    write an empty project
  onda-cli run <project.ond> <command> [json] [<command> [json]]...
                                               run commands and save the project
  onda-cli render <project.ond> <mix.wav|aiff|flac> [16|24|32|32f]
  onda-cli info <project.ond | audio file>
  onda-cli loudness <project.ond | audio file>
  onda-cli convert <in> <out.wav|aiff|flac> [16|24|32|32f] [sample-rate]
  onda-cli commands                            list every command
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(output) => {
            print(&output);
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("onda-cli: {message}");
            ExitCode::FAILURE
        }
    }
}

fn print(output: &str) {
    use std::io::Write;
    // A closed pipe (`| head`) is not an error worth reporting.
    let _ = writeln!(std::io::stdout(), "{}", output.trim_end());
}

fn text(value: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| e.to_string())
}

fn execute(session: &mut Session, id: &str, params: Value) -> Result<Value, String> {
    session
        .execute(id, &params)
        .map_err(|e| format!("{id}: {e}"))
}

fn open(path: &str) -> Result<Session, String> {
    let mut session = Session::default();
    let out = execute(&mut session, "file.open", json!({ "path": path }))?;
    for warning in out
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        eprintln!("onda-cli: {}", warning.as_str().unwrap_or_default());
    }
    Ok(session)
}

fn is_project(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e == onda_project::EXTENSION)
}

fn refuse_overwrite(path: &str) -> Result<(), String> {
    if Path::new(path).exists() {
        return Err(format!("{path} already exists"));
    }
    Ok(())
}

fn bits(text: Option<&String>) -> Result<SampleFormat, String> {
    match text.map(String::as_str) {
        Some("16") => Ok(SampleFormat::Int16),
        None | Some("24") => Ok(SampleFormat::Int24),
        Some("32") => Ok(SampleFormat::Int32),
        Some("32f") => Ok(SampleFormat::Float32),
        Some(other) => Err(format!("no bit depth {other:?}: 16, 24, 32 or 32f")),
    }
}

fn rate(text: &str) -> Result<u32, String> {
    text.parse()
        .ok()
        .filter(|r| (8_000..=384_000).contains(r))
        .ok_or_else(|| format!("{text:?} is not a sample rate"))
}

fn audio_info(path: &str) -> Result<Value, String> {
    let (audio, info) = read_file(Path::new(path)).map_err(|e| e.to_string())?;
    Ok(json!({
        "format": info.format.extension(),
        "bits": info.bits,
        "float": info.float,
        "sample_rate": audio.sample_rate,
        "channels": audio.channels.len(),
        "frames": audio.frames(),
        "seconds": audio.seconds(),
        "truncated": info.truncated,
    }))
}

fn convert(args: &[String]) -> Result<String, String> {
    let [input, output, rest @ ..] = args else {
        return Err("convert needs an input and an output file".into());
    };
    let format = FileFormat::from_path(Path::new(output))
        .ok_or("the output must be a .wav, .aiff or .flac file")?;
    let sample = bits(rest.first())?;
    let target = rest.get(1).map(|r| rate(r)).transpose()?;
    let (mut audio, _) = read_file(Path::new(input)).map_err(|e| e.to_string())?;
    if let Some(to) = target
        && to != audio.sample_rate
    {
        audio = AudioData {
            sample_rate: to,
            channels: audio
                .channels
                .iter()
                .map(|c| resample(c, audio.sample_rate, to))
                .collect(),
        };
    }
    write_file(Path::new(output), &audio, format, sample).map_err(|e| e.to_string())?;
    Ok(format!("wrote {output}"))
}

fn loudness(path: &str) -> Result<String, String> {
    let mut session = if is_project(path) {
        open(path)?
    } else {
        // Measure a file through an empty project at its own rate: nothing is changed.
        let (audio, _) = read_file(Path::new(path)).map_err(|e| e.to_string())?;
        let mut session = Session::default();
        execute(
            &mut session,
            "file.new",
            json!({ "sample_rate": audio.sample_rate }),
        )?;
        execute(&mut session, "media.import", json!({ "path": path }))?;
        session
    };
    text(&execute(&mut session, "analyze.loudness", json!({}))?)
}

fn run_commands(path: &str, rest: &[String]) -> Result<String, String> {
    let mut session = open(path)?;
    let mut outputs = Vec::new();
    let mut args = rest.iter().peekable();
    while let Some(id) = args.next() {
        let params = match args.peek() {
            Some(next) if next.starts_with('{') => {
                let next = args.next().map(String::as_str).unwrap_or_default();
                serde_json::from_str(next).map_err(|e| format!("{id}: bad parameters: {e}"))?
            }
            _ => json!({}),
        };
        let out = execute(&mut session, id, params)?;
        outputs.push(json!({ "command": id, "result": out }));
    }
    // Nothing is saved unless every command worked.
    if session.dirty() {
        execute(&mut session, "file.save", json!({}))?;
    }
    text(&Value::Array(outputs))
}

fn run(args: &[String]) -> Result<String, String> {
    let Some((verb, rest)) = args.split_first() else {
        return Ok(HELP.into());
    };
    match (verb.as_str(), rest) {
        ("help" | "--help" | "-h", _) => Ok(HELP.into()),
        ("--version" | "-V", _) => Ok(format!("onda-cli {}", env!("CARGO_PKG_VERSION"))),
        ("commands", []) => Ok(COMMANDS
            .iter()
            .map(|c| format!("{:<20} {:<22} {}\n", c.id, c.label, c.params))
            .collect()),
        ("demo", [path]) => {
            refuse_overwrite(path)?;
            let mut session = Session::default();
            execute(&mut session, "file.demo", json!({}))?;
            let out = execute(&mut session, "file.save", json!({ "path": path }))?;
            text(&out)
        }
        ("new", [path, extra @ ..]) => {
            refuse_overwrite(path)?;
            let rate = extra.first().map(|r| rate(r)).transpose()?;
            let mut session = Session::default();
            execute(&mut session, "file.new", json!({ "sample_rate": rate }))?;
            let out = execute(&mut session, "file.save", json!({ "path": path }))?;
            text(&out)
        }
        ("run", [path, rest @ ..]) if !rest.is_empty() => run_commands(path, rest),
        ("render", [path, output, extra @ ..]) => {
            let mut session = open(path)?;
            let params = json!({ "path": output, "bits": extra.first() });
            text(&execute(&mut session, "file.export", params)?)
        }
        ("info", [path]) if is_project(path) => {
            text(&execute(&mut open(path)?, "project.info", json!({}))?)
        }
        ("info", [path]) => text(&audio_info(path)?),
        ("loudness", [path]) => loudness(path),
        ("convert", rest) => convert(rest),
        _ => Err(format!("wrong arguments\n\n{HELP}")),
    }
}
