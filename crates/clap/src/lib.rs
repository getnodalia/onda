// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hosting CLAP plug-ins: Onda's own declarations of the CLAP ABI and a safe wrapper over them.
//!
//! This is the only crate in Onda with `unsafe` code. A plug-in is someone else's native code that
//! can crash or corrupt the process that loads it, so only `onda-plugin-host`, a separate process,
//! links this crate's loader.

#![allow(unsafe_code)]

pub mod ffi;
mod instance;
mod library;

pub use instance::{Activation, Event, Instance, Param, Ports};
pub use library::{Descriptor, Library};

/// Why a plug-in could not be loaded or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub(crate) fn err<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error(message.into()))
}
