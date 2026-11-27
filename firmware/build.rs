//! The linker script, and what the firmware was built from:
//!
//! - `MAGICBAR_COMMIT`: the commit, `3f9c2e1` or `3f9c2e1-dirty` (see
//!   `build_info.rs`), shown by `magicbar usb info`
//!
//! Reruns when the linker script, the sources (firmware, `core`, `protocol`) or the
//! commit change, so an unchanged firmware isn't rebuilt.

#[path = "../build_info.rs"]
mod build_info;

use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo::rustc-link-search={}", out.display());

    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let repo = here.join("..");
    println!("cargo::rustc-env=MAGICBAR_COMMIT={}", build_info::commit(&repo));

    for input in
        ["memory.x", "build.rs", "src", "../core/src", "../protocol/src", "../build_info.rs"]
    {
        println!("cargo::rerun-if-changed={}", here.join(input).display());
    }
    build_info::rerun_on_git(&repo);
}
