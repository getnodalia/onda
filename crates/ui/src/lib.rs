// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's window: the arrangement, mixer and piano roll drawn with Nodui, inside the Nodui
//! engine's panels and dialogs, styled by the Nodalia Design Language.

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

mod app;
mod arrange;
mod assistant;
mod automation;
mod browser;
mod chrome;
mod commands;
mod dock;
mod draw;
mod history;
mod home;
mod i18n;
mod icons;
mod inspector;
mod knob;
mod layout;
mod mixer;
mod overlays;
mod plugins;
mod prefs;
mod roll;
mod score;
mod shared;
mod surround;
mod theme;
mod widgets;

pub use app::{App, Options, Tab};
pub use chrome::NDL_CONTROLS_POSSIBLE;
pub use i18n::Lang;

/// Onda's icon, in the style the person chose: for the window, the desktop and Preferences.
pub fn app_icon() -> nodalia_app_icon::Chooser {
    nodalia_app_icon::Chooser::load(&nodalia_app_icon::apps::ONDA, Some(prefs::config_dir()))
}

/// Whether the window should be created without the desktop's title bar.
pub fn draws_own_frame() -> bool {
    nodalia_caption::WANTED || (NDL_CONTROLS_POSSIBLE && !prefs::Prefs::load().native_controls)
}
