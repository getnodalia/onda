// SPDX-License-Identifier: MIT OR Apache-2.0
//! A plug-in that takes its process down when started, for the scanner's tests.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_void};

use onda_clap::ffi::{CLAP_VERSION, clap_plugin_entry};

unsafe extern "C" fn init(_path: *const c_char) -> bool {
    std::process::abort()
}

unsafe extern "C" fn factory(_id: *const c_char) -> *const c_void {
    std::ptr::null()
}

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(init),
    deinit: None,
    get_factory: Some(factory),
};
