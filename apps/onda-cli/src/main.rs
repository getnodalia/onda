// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda without a window.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use nodalia_assistant::mcp::{Server, serve};
use onda_assistant::FileDesk;
use onda_dsp::resample;
use onda_media::{AudioData, FileFormat, SampleFormat, read_file, write_file};
use onda_session::{COMMANDS, Session, read_script};
use serde_json::{Value, json};

const HELP: &str = "\
onda-cli: Onda without a window

  onda-cli demo <project.ond>                 write the demo project
  onda-cli new <project.ond> [sample-rate]    write an empty project
  onda-cli run <project.ond> <command> [json] [<command> [json]]...
                                               run commands and save the project
  onda-cli script <project.ond> <script.json>  run a script as one change and save
  onda-cli mcp <project.ond>                   let an agent work on the project (MCP, stdio)
  onda-cli plugins [--rescan] [folder...]      list CLAP plug-ins (the system's, or those folders')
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
    // Nothing to say (the MCP server has said it all on the same pipe).
    if output.is_empty() {
        return;
    }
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

/// Let the session use the plug-ins of this computer, looked for only when one is asked about.
fn with_plugins(session: &mut Session) {
    if let Some(host) = onda_plugins::host_path() {
        let rack = onda_plugins::Scanned::new(host, onda_plugins::search_paths())
            .with_cache(onda_plugins::cache_path());
        session.set_plugins(Box::new(rack));
    }
}

fn open(path: &str) -> Result<Session, String> {
    let mut session = Session::default();
    with_plugins(&mut session);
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

fn run_script(path: &str, script: &str) -> Result<String, String> {
    let steps = read_script(Path::new(script)).map_err(|e| e.to_string())?;
    let mut session = open(path)?;
    let results = session
        .run_script("Run script", &steps)
        .map_err(|e| format!("{e}. Nothing was changed."))?;
    if session.dirty() {
        execute(&mut session, "file.save", json!({}))?;
    }
    text(&json!({ "done": results.len(), "results": results }))
}

fn plugins(folders: &[String]) -> Result<String, String> {
    let host = onda_plugins::host_path()
        .ok_or("onda-plugin-host is not installed beside onda-cli (or set ONDA_PLUGIN_HOST)")?;
    let afresh = folders.iter().any(|f| f == "--rescan");
    let folders: Vec<PathBuf> = folders
        .iter()
        .filter(|f| *f != "--rescan")
        .map(PathBuf::from)
        .collect();
    let dirs = if folders.is_empty() {
        onda_plugins::search_paths()
    } else {
        folders
    };
    let found = match onda_plugins::cache_path() {
        Some(cache) => onda_plugins::scan_cached(&host, &dirs, &cache, afresh),
        None => onda_plugins::scan(&host, &dirs),
    };
    serde_json::to_string_pretty(&found).map_err(|e| e.to_string())
}

/// Serves MCP on standard input and output until the agent closes it.
fn serve_mcp(path: &str) -> Result<String, String> {
    let (mut host, warnings) = FileDesk::open(Path::new(path))?;
    for warning in warnings {
        eprintln!("onda-cli: {warning}");
    }
    with_plugins(host.session_mut());
    serve(
        &Server::new("onda", env!("CARGO_PKG_VERSION")),
        &mut host,
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
    .map_err(|e| format!("mcp: {e}"))?;
    Ok(String::new())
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
        ("script", [path, script]) => run_script(path, script),
        ("mcp", [path]) => serve_mcp(path),
        ("plugins", folders) => plugins(folders),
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
