//! Build the firmware into the web app, so it flashes the firmware it matches (see
//! `magicbar_flash::embed`). Needs the firmware's target:
//! `rustup target add thumbv8m.main-none-eabihf`.

fn main() {
    magicbar_flash::embed::firmware();
}
