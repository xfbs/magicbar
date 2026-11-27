# magicbar plan

A living document: what's next, open questions, and the decisions that got us
here. How things work today is in [`docs/architecture.md`](docs/architecture.md).

## What it is

General-purpose firmware for the Pimoroni Galactic Unicorn (Pico 2 W / RP2350),
in Rust with Embassy: built-in apps on the 53×11 LED matrix, a `magicbar`
command, and an optional server.

- Flash it, run `magicbar usb setup`, done
- Fully usable offline: USB plus the buttons on the board
- Optionally connects to a server (ours, or self-hosted) for remote control,
  notifications, calendar, CI status, from the CLI or a web interface
- No user accounts: each board is its own small account, protected by its login
  code and a confirmation on the board

## Principles

- **Apps run on the board.** The server provides data, never pixels. Clock,
  alarm and timer keep working without Wi-Fi or server
- **Configurable on the board.** Settings can be changed with the buttons; the
  CLI is a convenience, not a requirement
- **No accounts.** Boards and CLIs are identified by keys. Logging in to a board
  takes its code *and* a press on the board
- **The server is trusted** with full access to its boards; changing a board's
  server takes USB. Self-host if you'd rather not trust ours
- **Buttons mean the same everywhere:** A next / +, B previous / −, C OK / the
  app's action, D back. Holding D opens the menu from anywhere
- **Develop on the host.** Apps, drawing and protocol logic are `no_std` crates
  that also run in the simulator and in host tests. The firmware only adds
  hardware

## Where things stand

Done:

- **Phase 1, foundation:** toolchain, display, simulator
- **Phase 2, the board on its own:** apps, menu, settings in flash, USB protocol,
  CLI
- **Phase 3, network:** Wi-Fi, network time, Network app
- **Phase 4 A–C, server:** keys, the encrypted link, logins over USB and with the
  login code

Then a review: CI (`just check`), server fixes and limits, and Wi-Fi changes that
fall back to the old network.

**Not yet tried on the board:** the Wi-Fi fallback (protocol 7).

## Next

### 4D. Calendar

- **Server:** fetches iCal links, expands repeating events, and sends the next
  24 h (at most 20 events) when they change
- **Board:** a Calendar app shows the next event and a countdown, and makes its
  own reminders, so they work offline
- Events in RAM first (see open questions)

### 4E. More from the server

- **Web interface:** cookie logins (random 256-bit, `HttpOnly`, `Secure`,
  `SameSite`; the server keeps a hash), the list of logins, settings, Wi-Fi
- **CI status** in the Status app
- **HTTP notify** for scripts

### 5. Later

- Signed firmware updates over the network (A/B slots), with the signing key off
  the server
- Locked mode: a board setting that accepts only notifications, calendar and
  status from the server; anything else must be signed by a key enrolled over USB
- Auto brightness from the light sensor
- The firmware inside the CLI (`magicbar usb flash`, no picotool)
- Replace `chrono` in the CLI and simulator with `jiff` (chrono is unmaintained;
  no vulnerability)

### App ideas

| App | Notes |
|---|---|
| Calendar | 4D |
| Status | coloured slots for CI, deploys (now a demo) |
| On air / busy | a big red light while in a call, from the CLI or server |
| Ambient | more screensavers (lava lamp), dimming at night |
| Notifications | a history to scroll back through? |

## Open questions

- **Messages to an offline board:** should the server queue notifications? For
  how long?
- **Web interface and limits:** the server's limits go by address. If the web
  interface sits behind a reverse proxy, they need the client's real address
- **Web login details:** the login page flow, cookies across several boards
- **Calendar:** events in flash too, so reminders survive a restart without
  network?
- **Scripts sending notifications:** HTTP with a per-board token? Issued how?
- **Registration abuse beyond the per-address limit:** only if it happens

## Decision log

- Rust and Embassy on the Galactic Unicorn (Pico 2 W)
- Use galactic-unicorn-oxide as the display driver, pinned git dependency
- Simulator on the host (`minifb`), shared `no_std` drawing code
- Scope: general-purpose app firmware, not CI-only
- Works offline, apps configurable on the board and via CLI
- Public relay server, no accounts. Identity by key pair
- Encrypted transport, server key checked by boards and CLIs (Noise)
- No extra hardware (sensors, RTC) for now
- Apps live in the shared `core` crate (not their own crate, not the firmware),
  so the simulator runs them. `scene` became `core`
- Flows: A/B/C/D = next/previous/OK/back everywhere, direct A/B app switching,
  apps declare settings and a shared menu edits them
- Hold **D** for the menu; hold C is the app's (alarm stop, timer edit)
- Apps may have small in-app edits (capture A–D while editing); one-off settings
  go in the menu
- Sounds are note sequences in `core`; the firmware plays them on the synth
- USB protocol: postcard + COBS framing, request/response only, CLI first
- CLI: `magicbar settings [app] [label] [value]` doubles as list/get/set
- No `magicbar flash` for now: picotool does it
- Time zones are POSIX TZ strings, taken from the system's zone files (protocol v2)
- Wi-Fi: one network; status in a Network app (no indicator)
- SNTP for time, kept as an option (`SYSTEM › NTP`) next to the server
- A = next / + everywhere (apps, menu list, values), B = previous / −. A is the
  top button. A swipes left, B right
- Server design: one Noise layer (`IK`), server trusted with full access (web
  interface, calendar, maybe OTA); X25519 keys; logins = the board's code + hold C
  on the board; CLI and web logins expire after 30 days unused
- CLI: `magicbar <device> <command>`, `usb` always there
- Signed commands / "dumb relay": not now; possible later as locked mode with
  USB-only key enrolment
- Noise via `clatter` everywhere (no heap on the board), checked against `snow`
  in a test
- Login code `XXXX-XXXX-XXXX`: 4 characters find the board, 8 are the secret.
  Shown on the Network app (four screens, C for the next)
- All logins are equal: any logged-in CLI can list and log out the others
- CI on GitHub Actions: format, clippy and docs (warnings fail), tests on Linux
  and macOS, the firmware build with its size, cargo-deny. `just check` runs the
  same. `rustfmt.toml`: width 100, flatter wraps
- Login codes kept as a keyed BLAKE2b hash, not Argon2: the code is random, the
  confirmation on the board is the real gate, and it's light on a small VM
- Server limits per address (IPv4, or IPv6 `/64`) only, not per board, so nobody
  can lock a board's code logins: 10 failed logins a minute, 5 new boards an hour,
  32 open connections
- Boards not seen for 90 days lose their login code
- Wi-Fi changes allowed through the server (for the web interface), made safe by
  trying the new network first and going back after 45 s if it fails (protocol 7)
- A request that times out on the server is dropped, never carried out late
