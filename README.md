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

### Server

```sh
cargo run -p magicbar-server                       # prints its key; data in ./server-data
magicbar usb server set 192.168.1.10:7700 <KEY>    # point the board at it (USB only)
magicbar usb server                                # → connected
magicbar usb login desk                            # the board vouches for this CLI
magicbar desk info                                 # now through the server, from anywhere

# Without USB: the login code is in the board's Network app, after "server ok"
magicbar login desk 7Q2K-M9XD-4H6P                 # hold C on the board to accept
magicbar desk logins                               # who's logged in
magicbar desk logout laptop                        # end someone's login
magicbar logout desk                               # end yours and forget the device
```

On the board, `SYSTEM › LOGOUT ALL` ends every login, and `SYSTEM › CODE NEW`
replaces the login code.

The first time, macOS may ask whether `magicbar-server` may accept incoming
connections.

Third-party licences: see `THIRD_PARTY.md`.

## CLI

```sh
cargo install --path cli              # installs `magicbar`
magicbar devices                      # boards on USB, known devices, this CLI's key
magicbar usb setup                    # guided: Wi-Fi + clock
magicbar usb settings                 # all settings
magicbar usb settings alarm time 06:45
magicbar usb wifi                     # status; also: wifi set NAME, wifi scan, wifi forget
magicbar usb time sync                # set the clock from this computer
magicbar usb notify "build failed" --color red
magicbar usb logs                     # device log since boot, then follow
```

`usb` is the board plugged in (`usb:2` if there are several). Other names will be
devices reached through the server (`~/.config/magicbar/devices.toml`).

- **Flashing:** a running board with this firmware (or the
  galactic-unicorn-oxide demo) reboots into BOOTSEL by itself. Otherwise hold
BOOTSEL while plugging in
- **Logs:** `magicbar logs` (from boot, then live), or live only on the USB
  serial port, e.g. `screen /dev/cu.usbmodem* 115200` (quit with `Ctrl-A K`)

## Controls

The simulator maps keys to the board's buttons (see `simulator/src/main.rs`).

| Board       | Simulator      | Does                                              |
| ----------- | -------------- | ------------------------------------------------- |
| A / B       | `A` / `B`      | next / previous app (Clock, Alarm, Timer, Pomodoro, Status, Network, Life) |
| C           | `C`            | app action (Clock: date, Alarm: on/off, Timer/Pomodoro: start/pause); hold: strong action (Alarm: stop, Timer: edit, Pomodoro: reset) |
| D           | `D`            | app action (Timer: reset, Pomodoro: skip); back / close in the menu; **hold: the menu** |
| SLEEP       | `S`            | display off; any button wakes it                  |
| BRIGHT+ / − | Up / Down      | brightness, 16 steps, with an overlay bar         |
| VOL±        | `+` / `-`      | volume, 16 steps, overlay bar and a pop (the simulator prints notes) |
| –           | `N`            | simulator only: a test notification (C dismisses) |
| –           | `W`            | simulator only: next fake Wi-Fi state (Network app) |

See `PLAN.md` for where this is going.
