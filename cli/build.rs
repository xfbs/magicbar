//! With the `flash` feature: builds the firmware (`cargo build --release` in
//! `firmware/`) and embeds it, so `magicbar usb flash` writes the firmware that
//! matches this CLI.
//!
//! The embedded file, `$OUT_DIR/firmware.bin`: the load address (4 bytes,
//! little-endian), then the image. `MAGICBAR_FIRMWARE_COMMIT` says what it was built
//! from. Without the feature, nothing happens.

#[path = "src/elf.rs"]
#[allow(dead_code)]
mod elf;

#[path = "../build_info.rs"]
mod build_info;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn main() {
    if std::env::var_os("CARGO_FEATURE_FLASH").is_none() {
        return;
    }
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let firmware = here.join("../firmware");
    build_firmware(&firmware);

    let elf = firmware.join("target/thumbv8m.main-none-eabihf/release/magicbar-firmware");
    let file = std::fs::read(&elf).unwrap_or_else(|e| panic!("{}: {e}", elf.display()));
    let image = elf::image(&file).unwrap_or_else(|why| panic!("{}: {why}", elf.display()));
    let mut embedded = image.base.to_le_bytes().to_vec();
    embedded.extend_from_slice(&image.bytes);
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("firmware.bin");
    std::fs::write(out, embedded).unwrap();

    let repo = here.join("..");
    println!("cargo::rustc-env=MAGICBAR_FIRMWARE_COMMIT={}", build_info::commit(&repo));
    // Whatever the firmware is built from: when one changes, build it in again.
    for input in [
        "../firmware/src",
        "../firmware/build.rs",
        "../firmware/memory.x",
        "../firmware/Cargo.toml",
        "../firmware/Cargo.lock",
        "../firmware/.cargo/config.toml",
        "../firmware/cyw43-firmware",
        "../core",
        "../protocol",
        "../build_info.rs",
        "src/elf.rs",
        "build.rs",
    ] {
        println!("cargo::rerun-if-changed={}", here.join(input).display());
    }
    build_info::rerun_on_git(&repo);
}

/// `cargo build --release` in `firmware/` (its own workspace, target and build
/// folder), without what this build passes down to build scripts: its compiler,
/// flags and folders are for the CLI, not the firmware.
fn build_firmware(firmware: &Path) {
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
            "building the firmware failed (its errors are above). The `flash` feature builds \
             it in: it needs `rustup target add thumbv8m.main-none-eabihf`. Without the \
             feature, the CLI builds without `flash` and `factory-reset`."
        );
    }
}
