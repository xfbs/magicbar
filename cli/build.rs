//! With the `flash` feature: build the firmware into the CLI, so `magicbar usb flash`
//! writes the firmware that matches it (see `magicbar_flash::embed`).

fn main() {
    if std::env::var_os("CARGO_FEATURE_FLASH").is_some() {
        magicbar_flash::embed::firmware();
    }
}
