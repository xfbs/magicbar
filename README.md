# magicbar

A desk display for CI status on a Pimoroni Galactic Unicorn (Pico 2 W /
RP2350), in Rust with Embassy.

The display driver comes from
[galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide),
pinned by commit.

## Run

```sh
cargo test -p magicbar-core           # core tests, on the host
cargo run -p magicbar-simulator       # simulator window
cd firmware && cargo run --release    # build and flash the board over USB
```

- **Flashing:** a running board with this firmware (or the
  galactic-unicorn-oxide demo) reboots into BOOTSEL by itself. Otherwise hold
BOOTSEL while plugging in
- **Logs:** USB serial, e.g. `screen /dev/cu.usbmodem* 115200` (quit with
  `Ctrl-A K`)

## Controls

The simulator maps keys to the board's buttons (see `simulator/src/main.rs`).

| Board       | Simulator      | Does                                              |
| ----------- | -------------- | ------------------------------------------------- |
| A / B       | `A` / `B`      | previous / next app (Clock, Status, Life)         |
| C           | `C`            | app action (Clock: date); hold for the menu (stub) |
| D           | `D`            | app action; closes the menu                       |
| SLEEP       | `S`            | for now: sends a test notification (C dismisses)  |
| BRIGHT+ / − | Up / Down      | brightness (hold to ramp)                         |
| VOL±        | `+` / `-`      | – (events only, logged)                           |

See `PLAN.md` for where this is going.
