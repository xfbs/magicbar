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

## Next

Roughly in order, top to bottom. Tick items off here; finished work is described in
[`docs/`](docs/), and decisions go in the log below.

### 0. The website, releases, the server online (doing now)

- [x] **magicbar.org:** `site/` (Zola 0.23, design "Instrument manual"), the web
  app built in at `/app/`, published to GitHub Pages by `site.yml` on every push
  to `main`. `just site` serves it locally
- [x] **The panel on the homepage runs the real code:** `panel/` (`magicbar-core`
  in WebAssembly, 69 KB) behind the existing `<led-panel interactive>`, with
  clickable buttons (A–D, sleep, volume, brightness) and keys when focused; the JS
  preview shows while it loads and stays if it can't, and with reduced motion
- [ ] The panel's sounds (the board's chimes) through the browser's audio, muted
  until clicked
- [ ] The panel on phones: the button columns squeeze the panel; e.g. move them
  under the frame (still left and right) below a certain width
- [ ] Self-host the fonts (now from Google Fonts)
- [x] **Releases:** `release.yml`. A tag `v1.2.3` (matching the crates' version)
  publishes a GitHub release: the CLI with flashing for Linux (x86_64, aarch64;
  static musl), macOS (Apple Silicon, Intel) and Windows; the server for Linux;
  the firmware as ELF and UF2 (`Image::to_uf2`, checked against picotool's);
  SHA256SUMS. Run by hand, it builds without publishing
- [ ] **The server at api.magicbar.org** (AlmaLinux 9, x86_64): two channels,
  stable (port 7700, each release) and nightly (port 7701, each push to `main`),
  each its own systemd service, data and key; CI deploys over SSH with its own key

### 1. Shipping: releases, flashing, deploying

- [ ] **Check on the board** what hasn't run there yet: login with a code (ask,
  accept, decline), `LOGOUT ALL` / `CODE NEW`, the four Network screens, Wi-Fi
  set through the server
- [ ] **Protocol compatibility and extensions,** one piece of work (it reshapes
  the protocol once):
  - The server stops reading requests: `Forward` carries the request as bytes,
    and the server only checks the login and passes them on. New requests then
    never need a server update. USB-only requests are enforced by the board alone
    (it already does)
  - The board decodes requests itself and answers `Unsupported` to ones it
    doesn't know, instead of failing
  - The server accepts a range of envelope versions, and messages are only ever
    added, so firmware, CLI and server can be updated one at a time. Needed before
    auto-deploy: a deploy must never cut boards off
  - Extensions get their own channel, `Request::App { app, payload }` →
    `Response::App { payload }`, routed on the board to that app's message
    handler. Variants are numbered by position in postcard, so extensions in a
    fork could otherwise collide with ours
  - Payloads fit in a frame (1024 bytes)
- [x] **Releases:** see above
- [ ] **Windows and the board's USB interface:** check on a real Windows machine
  whether the CLI can open it as is. Likely not: Windows attaches no driver to a
  vendor-specific interface unless the firmware asks for WinUSB (Microsoft OS 2.0
  descriptors), or the user runs Zadig. The same descriptors are needed for
  WebUSB on Windows
- [x] **The CLI flashes the board:** `magicbar usb flash` writes the firmware
  built into the CLI, so the two never drift apart. An opt-in feature (`flash`):
  its `build.rs` runs `cargo build --release` in `firmware/` and embeds the
  result; without it there's no `flash` command (CI and `just cli` always use it).
  It works like this: restart into boot mode through the reset
  interface, then erase, write, check and restart over PICOBOOT, no picotool. No
  `flash FILE`: picotool does that. `magicbar usb factory-reset` erases the
  settings area, the board's key included
  - PICOBOOT via the [`picoboot`](https://crates.io/crates/picoboot) crate
    (RP2350 support, MIT/Apache, transport kept separate): the CLI uses
    `picoboot-nusb`; the web interface gets a small WebUSB transport of our own.
    It's async (the CLI drives it with a tiny executor), and its transport must be
    `Send`, which WebUSB futures aren't: wrap them (one thread in the browser)
- [ ] **Server on api.magicbar.org** (1 GB, 1 core, IPv4): systemd (unit in
  [`docs/server.md`](docs/server.md)), a test from another network
- [ ] **Auto-deploy:** CI builds the server and deploys it to api.magicbar.org
  over SSH on every push to `main` (or every release)

### 2. Server

- [ ] **SQLite instead of JSON files** (`rusqlite`, bundled, so the musl build
  stays one file). Imports the JSON files once. Before tokens and web logins,
  which add tables

### 3. CI on the display

- [ ] **Notifications over HTTP:** a server URL plus a per-board token, for
  scripts and CI. Tokens made and revoked from the CLI
- [ ] **Status app with real data:** coloured slots for pipelines (pushed over
  HTTP, or the server polls GitHub Actions)

### 4. Calendar (4D)

- [ ] **Server:** fetch iCal links, expand repeating events, send the next 24 h
  (at most 20 events) when they change
- [ ] **Board:** a Calendar app with the next event and a countdown; its own
  reminders, so they work offline. Events in RAM first (see open questions)

### 5. Weather

- [ ] **Server:** fetches the forecast for each board's place every ~30 minutes
  (e.g. Open-Meteo: free, no key) and sends it when it changes: now, the next
  hours, today's high and low
- [ ] **The place:** set from the CLI or web app (a town name, looked up on the
  server, or coordinates), kept on the server, rounded (a town, not an address)
- [ ] **Board:** a Weather app: the temperature, a small pixel icon (sun, clouds,
  rain, snow, fog, thunder) that moves gently (drifting clouds, falling rain), and
  a strip for the hours ahead. °C / °F setting. Offline it shows the last forecast
  and how old it is
- [ ] Maybe: the temperature on the clock's second screen (C), and a passing note
  when rain is about to start ("RAIN IN 20 MIN")

### 6. Web interface (4E)

- [ ] **In Rust with Yew** (WebAssembly), served by the server, sharing the
  `protocol` types
- [ ] Cookie logins (random 256-bit, `HttpOnly`, `Secure`, `SameSite`; the server
  keeps a hash), the list of logins, settings, Wi-Fi
- [ ] Decide how the server's per-address limits work behind a reverse proxy
- [x] **Flashing over WebUSB** (Chrome and Edge): `web/`, a Yew page (`just web`)
  that connects to a board, shows what it runs, and flashes the firmware it
  carries. Restarts the board into boot mode, the browser asks once more for
  "RP2350 Boot", then erase / write / check with a progress bar and the board is
  found again without asking. A new board: BOOTSEL. Shares `flash/`
  (`magicbar-flash`) with the CLI; `web/src/boot.rs` is a WebUSB transport for
  `picoboot`
- [x] Web app built in CI (release, ~900 KB) and hosted at magicbar.org/app/
- [ ] Web app: timeouts for a boot ROM that stops answering; routes (`/app/flash/`,
  later settings and control) as copies of its page, since Pages can't rewrite
- [ ] **Setup in the browser** over WebUSB, like `magicbar usb setup` (Wi-Fi,
  clock): a board can be set up without installing anything

### 7. Updates over the network

- [ ] **Find out first** how hard it is: the RP2350 boot ROM has A/B partitions
  with "try before you buy", or `embassy-boot`. Settings stay at 0x1F0000; the
  2–4 MB part of the 4 MB flash leaves room for a second copy (the firmware is
  ~510 KB). Signing key off the server. If it's too much, the CLI's `flash` is
  enough

### Polish (any time)

**CLI:**

- [ ] Coloured `logs` output (by level)
- [ ] **A pass over all CLI text** (messages, errors, help): plain sentences, no
  semicolons joining two thoughts (`…; settings kept`), no parenthesised remarks
  (`(device went away, waiting…)`), the same words for the same things everywhere

**Board:**

- [x] Afterglow on changing digits (Clock, Timer, Pomodoro, Alarm), paused digits
  pulse (50–100 %), Pomodoro's dot breathes, Life crossfades between generations
- [ ] Smooth display changes, in this order (rule: any change of what's shown
  fades, slides, pulses or breathes; only the ringing alarm stays hard):
  - [x] Crossfade whenever the screen changes to something else (menu, editing,
    notifications, login question, app name → app, back to the clock)
  - [x] The brightness / volume overlay fades in and out
  - [x] Sleep and waking fade the display out and in
  - [x] Pulses instead of blinks (100 ↔ 50 %, `effects::PULSE_*`): the clock's
    `--:--`, the field being edited in the menu, the Network app's server icon;
    a ripple through its Wi-Fi bars. (Status slots: left until it has real data)
  - [x] The hold bar grows smoothly (its leading pixel lights gradually)
  - [x] The Timer's and Pomodoro's bars shrink smoothly (the end pixel dims)
  - [x] Apps crossfade when their state changes (Pomodoro reset / skip / next
    phase, Timer start / reset / finish / editor, Alarm on / off); waiting
    Pomodoro and Alarm (off) show the time at full
  - [x] App switching slides up and down: A brings the next app in from above.
    (The menu keeps its crossfade; a sideways slide there is an idea to try later)
- [ ] System notifications (e.g. `NEW WIFI FAILED`) go away by themselves
  (scroll once, like Pomodoro's `BREAK`) instead of waiting for C
- [ ] Alarm sound: a choice of a few in the alarm's settings
- [ ] Network app: show "trying home2…" while a Wi-Fi change is on trial
- [ ] Decide whether the server queues messages for an offline board (and for
  how long) before HTTP notifications

### Later

- [ ] Locked mode: a board setting that accepts only notifications, calendar and
  status from the server; anything else must be signed by a key enrolled over USB
- [ ] Auto brightness from the light sensor
- [ ] Replace `chrono` in the CLI and simulator with `jiff` (chrono is
  unmaintained; no vulnerability)

### App ideas

| App | Notes |
|---|---|
| Calendar | above |
| Status | above |
| Weather | above |
| On air / busy | a big red light while in a call, from the CLI or server |
| Ambient | more screensavers (lava lamp), dimming at night |
| Notifications | a history to scroll back through? |

## Open questions

- **Extensions in the CLI:** `cli` as a library others add subcommands to, a
  generic `magicbar desk app NAME …` for experiments, or both?
- **Messages to an offline board:** should the server queue notifications? For
  how long?
- **Web interface and limits:** the server's limits go by address. If the web
  interface sits behind a reverse proxy, they need the client's real address
- **Web login details:** the login page flow, cookies across several boards
- **Weather:** which provider (Open-Meteo, MET Norway, …), and their terms for a
  public server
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
  top button. A swipes left, B right (later: apps slide vertically, A from above;
  pages within an app slide sideways)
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
- Extensible = new message types without touching the server: the server passes
  requests on as bytes without reading them, and extensions use their own
  `Request::App { app, payload }` channel (no clashes with our variants). Done
  together with protocol compatibility
- Settings stay at 0x1F0000 (end of the first 2 MB); the rest of the 4 MB flash
  is for updates
- Flashing: the CLI (embedded firmware) and later the web interface over WebUSB,
  through the `picoboot` crate (not our own)
- Web interface in Rust with Yew; server on SQLite (`rusqlite`, bundled)
