//! For build scripts: build the firmware and embed it in the program being built,
//! so the program flashes the firmware it matches.
//!
//! ```ignore
//! // build.rs (with `magicbar-flash` as a build dependency)
//! magicbar_flash::embed::firmware();
//!
//! // in the program
//! static FIRMWARE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/firmware.bin"));
//! let image = magicbar_flash::Image::from_embedded(FIRMWARE);
//! // and env!("MAGICBAR_FIRMWARE_COMMIT") says what it was built from
//! ```

#[path = "../../build_info.rs"]
mod build_info;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::image;

/// Build the firmware (`cargo build --release` in `firmware/`), write it as
/// `$OUT_DIR/firmware.bin` (see [`Image::to_embedded`](crate::Image::to_embedded)),
/// set `MAGICBAR_FIRMWARE_COMMIT`, and tell Cargo when to do it again. For a crate
/// in the magicbar repository, called from its build script.
pub fn firmware() {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let repo = here.parent().expect("a crate in the magicbar repository").to_path_buf();
    let firmware = repo.join("firmware");
    build(&firmware);

    let elf = firmware.join("target/thumbv8m.main-none-eabihf/release/magicbar-firmware");
    let file = std::fs::read(&elf).unwrap_or_else(|e| panic!("{}: {e}", elf.display()));
    let mut image = image::image(&file).unwrap_or_else(|why| panic!("{}: {why}", elf.display()));
    image.pad_to_pages();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("firmware.bin");
    std::fs::write(out, image.to_embedded()).unwrap();

    println!("cargo::rustc-env=MAGICBAR_FIRMWARE_COMMIT={}", build_info::commit(&repo));
    // Whatever the firmware is built from: when one changes, build it in again.
    for input in [
        "firmware/src",
        "firmware/build.rs",
        "firmware/memory.x",
        "firmware/Cargo.toml",
        "firmware/Cargo.lock",
        "firmware/.cargo/config.toml",
        "firmware/cyw43-firmware",
        "core",
        "protocol",
        "flash/src",
        "build_info.rs",
    ] {
        println!("cargo::rerun-if-changed={}", repo.join(input).display());
    }
    build_info::rerun_on_git(&repo);
}

/// `cargo build --release` in `firmware/` (its own workspace, target and build
/// folder), without what this build passes down to build scripts: its compiler,
/// flags and folders are for the program, not the firmware.
fn build(firmware: &Path) {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build.current_dir(firmware).args(["build", "--release", "--locked"]);
    // Kept: where Cargo keeps its downloads, and how it reaches the network.
    let keep = |name: &str| {
        name == "CARGO_HOME"
            || ["CARGO_NET_", "CARGO_HTTP_", "CARGO_REGISTRIES_"]
                .iter()
                .any(|p| name.starts_with(p))
    };
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        let for_this_build = name.starts_with("CARGO")
            || name.starts_with("RUSTC")
            || name.starts_with("DEP_")
            || [
                "RUSTFLAGS",
                "RUSTDOCFLAGS",
                "TARGET",
                "HOST",
                "OUT_DIR",
                "PROFILE",
                "OPT_LEVEL",
                "DEBUG",
                "NUM_JOBS",
            ]
            .contains(&name.as_str());
        if for_this_build && !keep(&name) {
            build.env_remove(&name);
        }
    }
    // Its progress to stderr: a build script's stdout is read by Cargo.
    build.stdout(Stdio::from(std::io::stderr()));
    let status = build.status().expect("running cargo for the firmware");
    if !status.success() {
        panic!(
            "building the firmware failed (its errors are above). It needs the firmware's \
             target: `rustup target add thumbv8m.main-none-eabihf`."
        );
    }
}
