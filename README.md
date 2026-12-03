# magicbar

Firmware for the [Pimoroni Galactic
Unicorn](https://shop.pimoroni.com/products/space-unicorns?variant=40842033561683)
(the **Pico 2 W** / RP2350 version), in Rust with Embassy, plus a `magicbar`
command and an optional server.

The 53×11 LED matrix becomes a small desk display with built-in apps:
**clock**, **alarm**, **timer**, **pomodoro**, **status**, **network**, and a
Game of Life screensaver. Everything works offline, from the buttons on the
board or over USB.  With a server, you can reach the board from anywhere:
change settings, send notifications, read its log.

- **Offline first.** Clock, alarm and timer never need the network. Wi-Fi and the
  server are extras
- **No accounts.** Boards and computers are identified by keys. Logging in to a
  board takes its login code *and* someone at the board holding a button
- **One protocol.** The same requests work over USB and through the server

Docs: [how it works](docs/architecture.md), [running a server](docs/server.md),
[decisions](docs/decisions.md), [what's next](#roadmap).

## Getting started

You need a Galactic Unicorn with a Pico 2 W and a USB cable.

The quickest way is the web installer at [magicbar.org/app](https://magicbar.org/app/)
(Chrome or Edge). Or download `magicbar` for Linux, macOS or Windows from the
[latest release](https://github.com/xfbs/magicbar/releases/latest); each carries
its matching firmware:

```sh
magicbar usb flash                        # writes the firmware to the board
magicbar usb setup                        # Wi-Fi and clock, guided
```

From source, with Rust (stable) and [`just`](https://github.com/casey/just):

```sh
rustup target add thumbv8m.main-none-eabihf
just cli                                  # installs `magicbar`, the firmware built in
```

A board already running this firmware restarts into its USB boot mode by itself
when you flash it. The first time, hold **BOOTSEL** while plugging it in.
Settings survive reflashing. (`cd firmware && cargo run --release` flashes with
[`picotool`](https://github.com/raspberrypi/picotool) instead, for development.)

Flashing is an optional feature of the CLI: `just cli` is `cargo install --path
cli --features flash`, which builds the firmware into it. A plain `cargo install
--path cli` doesn't need the firmware's toolchain, and has no `flash` or
`factory-reset`.

## The `magicbar` command

```
magicbar <DEVICE> <COMMAND>
```

`usb` is the board plugged in (`usb:2` if there are several). Other names are
boards you've logged in to through a server (see below).

| Command | Does |
|---|---|
| `magicbar devices` | boards on USB, boards you know, this computer's key |
| `magicbar usb setup` | guided setup: Wi-Fi and clock |
| `magicbar usb info` | firmware, uptime, clock, the board's key |
| `magicbar usb settings` | all settings; `settings alarm` one app's; `settings alarm time 06:45` changes one |
| `magicbar usb time` / `time sync` | compare the clock with this computer / set it, with the time zone |
| `magicbar usb notify "build failed" --color red` | show a notification |
| `magicbar usb logs` | the board's log since it started, then new lines as they come |
| `magicbar usb wifi` | Wi-Fi status; also `wifi set NAME`, `wifi scan`, `wifi forget` |
| `magicbar usb flash` | write the firmware built into this `magicbar` (settings kept) |
| `magicbar usb factory-reset` | erase everything the board saved, its key too: it starts as new |
| `magicbar usb reboot` / `bootsel` | restart / restart into USB boot mode |

Changing the Wi-Fi network is safe even from afar: the board tries the new network
and keeps it only if it works (it gets an address, and reaches the server again
if it had been connected). Otherwise it goes back to the old one after 45 s.

### Through a server

With a server (see [running a server](docs/server.md)), every command above works
from anywhere, with the board's name in place of `usb`:

```sh
magicbar usb server set 192.168.1.10:7700 <KEY>   # point the board at it (USB only)
magicbar usb server                               # → connected
magicbar usb login desk                           # log in while it's plugged in…
magicbar login desk 7Q2K-M9XD-4H6P                # …or with its login code: hold C on the board
magicbar desk info                                # from now on, from anywhere
magicbar desk logins                              # who's logged in, from where
magicbar desk logout laptop                       # end someone's login
magicbar logout desk                              # end yours, and forget the board
```

The login code is on the Network app's last screen. Logins that go unused for
30 days expire. On the board, `SYSTEM › LOGOUT ALL` ends every login and
`SYSTEM › CODE NEW` makes a new code.

The command keeps its key in `~/.config/magicbar/key` and the boards it knows in
`devices.toml` next to it (or `$XDG_CONFIG_HOME/magicbar`, or
`$MAGICBAR_CONFIG_DIR`).

## On the board

| Button | Tap | Hold |
|---|---|---|
| **A** / **B** | next / previous app; in the menu: next / previous, + / − | repeats |
| **C** | the app's action (Clock: date, Alarm: on/off, Timer: start/pause, Network: next screen) | the app's strong action (Alarm: stop, Timer: edit, Pomodoro: reset) |
| **D** | the app's second action (Timer: reset, Pomodoro: skip); in the menu: back | **the menu** |
| **SLEEP** | display off; any button wakes it | |
| **BRIGHT±** / **VOL±** | brightness / volume, 16 steps | repeats |

- **The menu** has the current app's settings first, then `SYSTEM`: time, date,
  UTC offset, network time (`NTP`), `LOGOUT ALL`, `CODE NEW`. It closes after
  30 s without a press
- **An alarm** takes over the screen: any tap snoozes, holding C stops it
- **Notifications** stay until C dismisses them
- **A login question** (`LOGIN? laptop`): hold C to accept, tap D to decline.
  It goes away by itself after 2 minutes
- After 5 minutes without a press, the board goes back to the clock, unless a
  Timer, Pomodoro or snoozed alarm is counting down on screen

The Network app has four screens (C for the next one): an overview, Wi-Fi
details, the server connection, and the login code. Green means connected, amber
working on it, red failed.

## Development

```sh
cargo run -p magicbar-simulator     # the apps in a window, keys as buttons
just check                          # everything CI checks: format, clippy, docs, tests, firmware, deny
just size                           # flash and RAM the firmware uses
```

The simulator maps **A B C D** to the buttons, **S** to SLEEP, **↑ ↓** to
brightness, **+ −** to volume, **N** to a test notification and **W** to the next
fake Wi-Fi state. Escape quits.

| Crate | What |
|---|---|
| `core/` | everything above the hardware: apps, menu, input, drawing, settings, time zones. `no_std`, tested on the host |
| `protocol/` | the messages, for USB and the encrypted server link. `no_std` |
| `firmware/` | the board: display, buttons, sound, USB, Wi-Fi, flash, server connection. Its own workspace |
| `simulator/` | runs `core` in a window |
| `cli/` | the `magicbar` command |
| `server/` | `magicbar-server` |

Without a debug probe, the log is the main tool: `magicbar usb logs`, or live on
the USB serial port (`screen /dev/cu.usbmodem* 115200`, quit with `Ctrl-A K`).

## Roadmap

Roughly in order:

1. **Online:** the server at api.magicbar.org, with a stable and a nightly
   channel deployed by CI. Before that is announced: firmware, CLI and server can
   be updated one at a time, and extensions get their own message channel
2. **CI on the display:** notifications over HTTP with per-board tokens, and a
   Status app with real pipeline data. The server moves to SQLite first
3. **Calendar:** the server fetches iCal links, the board shows the next event
   and reminds by itself, offline too
4. **Weather:** the forecast for the board's place, in a Weather app
5. **Web interface:** logging in to a board and controlling it in the browser,
   and setup over WebUSB
6. **Updates over the network,** if it turns out to be feasible

App ideas for later: on air / busy light, more screensavers, a notification
history, locked mode, auto brightness.

## Licence

MIT, see [`LICENSE.md`](LICENSE.md). Third-party parts (the Wi-Fi chip's firmware, the
display driver): see [`THIRD_PARTY.md`](THIRD_PARTY.md).
