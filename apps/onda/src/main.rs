// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda, the desktop app.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unimplemented,
        clippy::todo,
        clippy::unreachable
    )
)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod png;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use onda_ui::{App, Lang, Options, Tab};

const HELP: &str = "\
Onda, Nodalia's audio workstation

  onda [project.ond] [options]

  --demo               open the demo project
  --mixer              start on the mixer
  --roll               open the piano roll
  --devices            open the device rack
  --score              show the score
  --assistant          open the assistant
  --mcp                connect an AI agent to the open window (allow it in Preferences)
  --light, --dark      override the theme
  --lang en|es         override the language
  --screenshot FILE    save a picture of the window and quit
  --size WxH           window size
  --version, --help
";

struct Args {
    options: Options,
    screenshot: Option<PathBuf>,
    size: [f32; 2],
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut out = Args {
        options: Options::default(),
        screenshot: None,
        size: [1360.0, 860.0],
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--demo" => out.options.demo = true,
            "--mixer" => out.options.tab = Tab::Mixer,
            "--roll" => out.options.roll = true,
            "--devices" => out.options.devices = true,
            "--score" => out.options.score = true,
            "--assistant" => out.options.assistant = true,
            "--light" => out.options.dark = Some(false),
            "--dark" => out.options.dark = Some(true),
            "--lang" => {
                out.options.lang = Some(match value("--lang")?.as_str() {
                    "es" => Lang::Es,
                    "en" => Lang::En,
                    other => return Err(format!("unknown language {other}")),
                });
            }
            "--screenshot" => out.screenshot = Some(value("--screenshot")?.into()),
            "--size" => {
                let text = value("--size")?;
                let parsed = text
                    .split_once('x')
                    .and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?]));
                out.size = parsed
                    .filter(|s| s.iter().all(|v| (200.0..=10_000.0).contains(v)))
                    .ok_or_else(|| format!("bad size {text}"))?;
            }
            "--version" => {
                println!("onda {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(None);
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            path => out.options.open = Some(path.into()),
        }
    }
    Ok(Some(out))
}

struct Window {
    app: App,
    screenshot: Option<PathBuf>,
    send: Sender<Arc<egui::ColorImage>>,
    picture: Receiver<Arc<egui::ColorImage>>,
    started: Instant,
    frames: u32,
    asked: bool,
}

impl Window {
    /// Take the picture once the window has settled, write it and close.
    fn picture(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else {
            return;
        };
        self.frames += 1;
        ctx.request_repaint();
        let image = self.picture.try_recv().ok();
        if let Some(image) = image {
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            let [width, height] = image.size;
            let written = png::encode(width, height, &rgba)
                .ok_or_else(|| "bad image".to_owned())
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
            if let Err(e) = written {
                eprintln!("onda: {}: {e}", path.display());
            }
            self.screenshot = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.asked && self.frames > 10 && self.started.elapsed().as_millis() > 1_200 {
            self.asked = true;
            let send = self.send.clone();
            ctx.request_screenshot(move |image| {
                // The window is gone if nobody is waiting any more.
                let _ = send.send(image);
            });
        }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        frame.set_traffic_lights_position(ui.ctx(), self.app.title_row(), 14.0);
        self.app.show(ui);
        let ctx = ui.ctx().clone();
        self.picture(&ctx);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.window_fill.to_normalized_gamma_f32()
    }
}

fn main() -> ExitCode {
    // `onda --mcp`: the pipe an agent starts to work in the window that is already open.
    if nodalia_assistant::live::wanted() {
        return match nodalia_assistant::live::stdio("onda", "Onda") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("onda: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("onda: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let icon = onda_ui::app_icon();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Onda")
        .with_icon(icon.window_icon())
        .with_app_id("dev.danielmiguelt.Onda")
        .with_inner_size(args.size)
        .with_min_inner_size([900.0, 560.0])
        .with_decorations(!onda_ui::draws_own_frame());
    let viewport = if cfg!(target_os = "macos") {
        viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_titlebar_buttons_shown(true)
    } else {
        viewport
    };
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let run = eframe::run_native(
        "Onda",
        native,
        Box::new(move |cc| {
            if let Err(e) = icon.install(&cc.egui_ctx) {
                eprintln!("onda: the app icon was not shown in the system: {e}");
            }
            let (send, picture) = channel();
            Ok(Box::new(Window {
                app: App::new(args.options),
                screenshot: args.screenshot,
                send,
                picture,
                started: Instant::now(),
                frames: 0,
                asked: false,
            }))
        }),
    );
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("onda: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn args(text: &str) -> Result<bool, String> {
        parse(text.split_whitespace().map(str::to_owned)).map(|a| a.is_some())
    }

    #[test]
    fn hostile_arguments_are_errors() {
        assert_eq!(args("--demo --dark song.ond"), Ok(true));
        for bad in [
            "--size",
            "--size 1x",
            "--size 9e99x9e99",
            "--lang xx",
            "--nope",
        ] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }
}
