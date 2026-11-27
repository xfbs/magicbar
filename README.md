# magicbar

A desk display for CI status on a Pimoroni Galactic Unicorn (Pico 2 W /
RP2350), in Rust with Embassy.

The display driver comes from
[galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide),
pinned by commit.

## Run

```sh
cargo test --workspace                # host tests: core, protocol, cli
cargo run -p magicbar-simulator       # simulator window
cd firmware && cargo run --release    # build and flash the board over USB
cargo run -p magicbar-cli -- info     # talk to the board (see below)
```

### Wi-Fi (development)

Until the CLI can set Wi-Fi credentials, a network can be given at build time:

```sh
cd firmware
MAGICBAR_WIFI_SSID=MyNetwork MAGICBAR_WIFI_PASSWORD=secret cargo run --release
```

Without them, the board scans and logs the networks it can see (`magicbar logs`).
2.4 GHz networks only. Third-party licences: see `THIRD_PARTY.md`.

## CLI

```sh
cargo install --path cli              # installs `magicbar`
magicbar settings                     # all settings
magicbar settings alarm time 06:45    # change one
magicbar time sync                    # set the clock from this computer
magicbar notify "build failed" --color red
magicbar logs                         # device log since boot, then follow
```

- **Flashing:** a running board with this firmware (or the
  galactic-unicorn-oxide demo) reboots into BOOTSEL by itself. Otherwise hold
BOOTSEL while plugging in
- **Logs:** `magicbar logs` (from boot, then live), or live only on the USB
  serial port, e.g. `screen /dev/cu.usbmodem* 115200` (quit with `Ctrl-A K`)

## Controls

The simulator maps keys to the board's buttons (see `simulator/src/main.rs`).

| Board       | Simulator      | Does                                              |
| ----------- | -------------- | ------------------------------------------------- |
| A / B       | `A` / `B`      | previous / next app (Clock, Alarm, Timer, Status, Life) |
| C           | `C`            | app action (Clock: date, Alarm: on/off, Timer: start/pause); hold for the menu |
| D           | `D`            | app action (Timer: reset; hold to edit); back / close in the menu |
| SLEEP       | `S`            | display off; any button wakes it                  |
| BRIGHT+ / − | Up / Down      | brightness, 16 steps, with an overlay bar         |
| VOL±        | `+` / `-`      | volume, 16 steps, overlay bar and a pop (the simulator prints notes) |
| –           | `N`            | simulator only: a test notification (C dismisses) |

See `PLAN.md` for where this is going.
