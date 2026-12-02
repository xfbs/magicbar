//! The firmware's ELF file as a UF2 file, for dragging onto the board's boot drive:
//!
//! ```sh
//! cargo run -p magicbar-flash --example uf2 -- magicbar-firmware magicbar-firmware.uf2
//! ```

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let [_, elf, out] = args.as_slice() else {
        eprintln!("usage: uf2 FIRMWARE.elf OUT.uf2");
        return ExitCode::FAILURE;
    };
    let converted = std::fs::read(elf)
        .map_err(|e| format!("{elf}: {e}"))
        .and_then(|file| magicbar_flash::image(&file).map_err(|why| format!("{elf}: {why}")))
        .and_then(|image| std::fs::write(out, image.to_uf2()).map_err(|e| format!("{out}: {e}")));
    match converted {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
