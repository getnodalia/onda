// SPDX-License-Identifier: MIT OR Apache-2.0
//! A loaded `.clap` file and the plug-ins it offers.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::ffi::{
    CLAP_PLUGIN_FACTORY_ID, clap_plugin_descriptor, clap_plugin_entry, clap_plugin_factory,
};
use crate::{Error, err};

/// The longest string read from a plug-in, in bytes.
const MAX_STRING: usize = 4096;
/// The most plug-ins read from one file.
const MAX_PLUGINS: u32 = 1024;
/// The most features read from one descriptor.
const MAX_FEATURES: usize = 64;

/// What a plug-in says it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Descriptor {
    /// Its permanent identifier, such as `com.example.gain`.
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub description: String,
    /// `audio-effect`, `instrument`, `stereo` and the like.
    pub features: Vec<String>,
}

pub(crate) struct Loaded {
    entry: *const clap_plugin_entry,
    factory: *const clap_plugin_factory,
    /// Kept last, so the code stays mapped while `deinit` runs.
    _library: Option<libloading::Library>,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: `entry` points into the still loaded library (or a static), `init` succeeded, and
        // every instance holds an `Rc` to this value, so none is alive any more.
        unsafe {
            if let Some(deinit) = (*self.entry).deinit {
                deinit();
            }
        }
    }
}

/// A loaded `.clap` file.
pub struct Library {
    loaded: Rc<Loaded>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Library")
    }
}

/// The file to load: on macOS a `.clap` is a bundle with the code inside.
fn binary(path: &Path) -> PathBuf {
    if path.is_dir()
        && let Some(stem) = path.file_stem()
    {
        return path.join("Contents").join("MacOS").join(stem);
    }
    path.to_path_buf()
}

/// A string from a plug-in, cut at [`MAX_STRING`].
///
/// # Safety
/// `pointer` is null or points at a NUL-terminated string.
pub(crate) unsafe fn string(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    let mut bytes = Vec::new();
    for i in 0..MAX_STRING {
        // SAFETY: the string is NUL-terminated and nothing is read past its NUL.
        let byte = unsafe { *pointer.add(i) } as u8;
        if byte == 0 {
            break;
        }
        bytes.push(byte);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Library {
    /// Load a `.clap` file. Its code runs in this process from here on.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let file = binary(path);
        // The loader's message already names the file.
        let fail = |e: libloading::Error| Error(e.to_string());
        // SAFETY: loading runs the library's initialisers. The caller is the plug-in host process,
        // which exists to run untrusted plug-in code away from the application.
        let library = unsafe { libloading::Library::new(&file) }.map_err(fail)?;
        // SAFETY: `clap_entry` is the exported data symbol the CLAP ABI defines with this type.
        let entry = unsafe {
            library
                .get::<*const clap_plugin_entry>(b"clap_entry\0")
                .map(|s| *s)
        }
        .map_err(fail)?;
        // SAFETY: `entry` points at the library's entry table, kept mapped by `library`.
        unsafe { Self::start(entry, path, Some(library)) }
    }

    /// Use a plug-in entry that is part of this program.
    ///
    /// # Safety
    /// `entry` and everything it returns must follow the CLAP ABI.
    pub unsafe fn from_entry(entry: &'static clap_plugin_entry) -> Result<Self, Error> {
        // SAFETY: the caller's promise.
        unsafe { Self::start(entry, Path::new("built-in"), None) }
    }

    /// # Safety
    /// `entry` follows the CLAP ABI and lives as long as `library`.
    unsafe fn start(
        entry: *const clap_plugin_entry,
        path: &Path,
        library: Option<libloading::Library>,
    ) -> Result<Self, Error> {
        if entry.is_null() {
            return err("the file has no CLAP entry");
        }
        // SAFETY: non-null and valid per the caller.
        let table = unsafe { &*entry };
        if table.clap_version.major < 1 {
            return err("the plug-in uses a CLAP version from before 1.0");
        }
        let (Some(init), Some(get_factory)) = (table.init, table.get_factory) else {
            return err("the CLAP entry is incomplete");
        };
        let c_path = CString::new(path.to_string_lossy().into_owned())
            .map_err(|_| Error("the path has a NUL byte".to_owned()))?;
        // SAFETY: called once, before anything else, with the path of the file.
        if !unsafe { init(c_path.as_ptr()) } {
            return err(format!("{}: the plug-in failed to start", path.display()));
        }
        // SAFETY: `init` succeeded and the id is a NUL-terminated string.
        let factory = unsafe { get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) }.cast();
        let loaded = Loaded {
            entry,
            factory,
            _library: library,
        };
        if loaded.factory.is_null() {
            return err(format!("{}: it has no plug-in factory", path.display()));
        }
        Ok(Self {
            loaded: Rc::new(loaded),
        })
    }

    /// The plug-ins the file offers.
    pub fn descriptors(&self) -> Vec<Descriptor> {
        // SAFETY: the factory is valid while `loaded` is.
        let factory = unsafe { &*self.loaded.factory };
        let (Some(count), Some(get)) = (factory.get_plugin_count, factory.get_plugin_descriptor)
        else {
            return Vec::new();
        };
        // SAFETY: calls on the factory with itself, as the ABI asks.
        let n = unsafe { count(self.loaded.factory) }.min(MAX_PLUGINS);
        (0..n)
            .filter_map(|i| {
                // SAFETY: `i` is below the count; a null result is skipped.
                let d = unsafe { get(self.loaded.factory, i) };
                // SAFETY: a non-null descriptor stays valid while the library is loaded.
                (!d.is_null()).then(|| unsafe { read_descriptor(&*d) })
            })
            .filter(|d| !d.id.is_empty())
            .collect()
    }

    pub(crate) fn loaded(&self) -> Rc<Loaded> {
        Rc::clone(&self.loaded)
    }

    pub(crate) fn factory(&self) -> *const clap_plugin_factory {
        self.loaded.factory
    }
}

/// # Safety
/// The descriptor's pointers follow the CLAP ABI.
unsafe fn read_descriptor(d: &clap_plugin_descriptor) -> Descriptor {
    let mut features = Vec::new();
    if !d.features.is_null() {
        for i in 0..MAX_FEATURES {
            // SAFETY: the list ends with a null pointer and reading stops there.
            let feature = unsafe { *d.features.add(i) };
            if feature.is_null() {
                break;
            }
            // SAFETY: a non-null entry is a NUL-terminated string.
            features.push(unsafe { string(feature) });
        }
    }
    // SAFETY: the descriptor's strings are NUL-terminated or null.
    unsafe {
        Descriptor {
            id: string(d.id),
            name: string(d.name),
            vendor: string(d.vendor),
            version: string(d.version),
            description: string(d.description),
            features,
        }
    }
}

/// A fixed-size name field, up to its NUL.
pub(crate) fn name(field: &[c_char]) -> String {
    let bytes: Vec<u8> = field
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A NUL-terminated copy of an identifier.
pub(crate) fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|_| Error(format!("{text:?} has a NUL byte")))
}

/// Compare a plug-in's string with one of CLAP's identifiers.
///
/// # Safety
/// `a` is null or NUL-terminated.
pub(crate) unsafe fn same(a: *const c_char, b: &CStr) -> bool {
    // SAFETY: checked for null, NUL-terminated per the caller.
    !a.is_null() && unsafe { CStr::from_ptr(a) } == b
}
