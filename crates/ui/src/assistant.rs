// SPDX-License-Identifier: MIT OR Apache-2.0
//! The AI assistant: the suite's shared chat at the right edge, its button in the top bar, its
//! part of Preferences and the person's own agents over MCP. What it can do is in
//! `onda-assistant`.

use std::sync::Arc;

use egui::{Context, Ui};
use nodalia_assistant::{Assistant, Host, Lang};
use nodalia_theme::office::Look;
use onda_assistant::Desk;

use crate::app::{App, Overlay};
use crate::i18n::Lang as Ours;

/// The program's name for the assistant's settings and for MCP.
const APP: &str = "onda";
/// The top bar's button.
const BUTTON: f32 = 30.0;

pub(crate) fn new(ctx: &Context) -> Assistant {
    let wake = ctx.clone();
    let waker: nodalia_assistant::Waker = Arc::new(move || paint_soon(&wake));
    if cfg!(test) {
        Assistant::with_settings(nodalia_assistant::Settings::default(), waker)
    } else {
        Assistant::for_app(APP, waker).reachable_as(APP, env!("CARGO_PKG_VERSION"))
    }
}

/// Paint even while the window is hidden, which is when an agent works alone.
fn paint_soon(ctx: &Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
    ctx.request_repaint();
}

fn lang(ours: Ours) -> Lang {
    Lang::from_code(ours.id())
}

impl App {
    /// Whether the person wants the assistant at all.
    pub(crate) fn assistant_offered(&self) -> bool {
        self.assistant.as_ref().is_some_and(|a| a.settings.enabled)
    }

    /// Whether the chat is on screen.
    pub(crate) fn assistant_open(&self) -> bool {
        self.assistant_offered() && self.assistant.as_ref().is_some_and(|a| a.open)
    }

    /// Open or close the chat, or show where to turn it on.
    pub(crate) fn toggle_assistant(&mut self) {
        if !self.assistant_offered() {
            self.overlay = Overlay::Preferences;
        } else if let Some(a) = &mut self.assistant {
            a.open = !a.open;
        }
    }

    /// Run `f` with the assistant and its hands on the project. The assistant lives in the app
    /// and its desk borrows the session, so it is taken out for the duration.
    fn with_assistant<R>(
        &mut self,
        f: impl FnOnce(&mut Assistant, &mut dyn Host) -> R,
    ) -> Option<R> {
        let mut assistant = self.assistant.take()?;
        let ours = self.lang();
        assistant.lang = lang(ours);
        let (track, clip) = {
            let m = self.shared.model.borrow();
            (m.track, m.clip)
        };
        let rate = f64::from(self.session.project().sample_rate.max(1));
        let playhead = self.position() as f64 / rate;
        let mut desk = Desk::new(&mut self.session);
        desk.track = track;
        desk.clip = clip;
        desk.playhead = playhead;
        desk.lang = lang(ours);
        let out = f(&mut assistant, &mut desk);
        self.assistant = Some(assistant);
        Some(out)
    }

    /// Once a frame: the model's pending calls and the person's own agents.
    pub(crate) fn assistant_tick(&mut self, ctx: &Context) {
        if self.with_assistant(|a, host| a.poll(host)).unwrap_or(false) {
            paint_soon(ctx);
        }
    }

    /// The top bar's button, which opens and closes the chat.
    pub(crate) fn assistant_button(&mut self, ui: &mut Ui) {
        if !self.assistant_offered() {
            return;
        }
        let ours = self.lang();
        let look = Look::new(self.palette());
        let Some(a) = &mut self.assistant else {
            return;
        };
        a.lang = lang(ours);
        let label = a.lang.t("Assistant");
        nodalia_assistant::ui::button_sized(ui, &look, a, BUTTON)
            .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, label));
    }

    /// The chat, filling `ui`.
    pub(crate) fn assistant_panel(&mut self, ui: &mut Ui) {
        let look = Look::new(self.palette());
        let open = self
            .with_assistant(|a, host| nodalia_assistant::ui::panel(ui, &look, a, host))
            .is_some_and(|o| o.open_preferences);
        if open {
            self.overlay = Overlay::Preferences;
        }
    }

    /// The assistant's part of Preferences.
    pub(crate) fn assistant_preferences(&mut self, ui: &mut Ui) {
        let ours = self.lang();
        let look = Look::new(self.palette());
        if let Some(a) = &mut self.assistant {
            a.lang = lang(ours);
            nodalia_assistant::ui::preferences_page(ui, &look, a, "Onda");
        }
    }
}
