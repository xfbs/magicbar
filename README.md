# magicbar

A desk display for CI status on a Pimoroni Galactic Unicorn (Pico 2 W /
RP2350), in Rust with Embassy.

The display driver comes from
[galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide),
pinned by commit.

## Run

```sh
cargo test -p magicbar-scene          # scene tests, on the host
cargo run -p magicbar-simulator       # simulator window
cd firmware && cargo run --release    # build and flash the board over USB
```

- **Flashing:** a running board with this firmware (or the
  galactic-unicorn-oxide demo) reboots into BOOTSEL by itself. Otherwise hold
BOOTSEL while plugging in
- **Logs:** USB serial, e.g. `screen /dev/cu.usbmodem* 115200` (quit with
  `Ctrl-A K`)

## Controls

| Board           | Simulator      | Does                    |
| --------------- | -------------- | ----------------------- |
| A               | `A` / Space    | next demo scene         |
| B               | `B`            | scroll a test message   |
| BRIGHT+ / −     | Up / Down      | brightness              |
