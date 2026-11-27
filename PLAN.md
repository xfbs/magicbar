# magicbar plan

A living document: edit freely. Decisions go in the log at the bottom, open
questions in their own section.

## What it is

General-purpose firmware for the Pimoroni Galactic Unicorn (Pico 2 W / RP2350),
in Rust with Embassy. It runs a set of built-in apps (clock, alarm, timer,
notifications, calendar, …) on the 53×11 LED matrix.

- Flash the UF2, run `magicbar setup`, done
- Fully usable offline: USB setup plus the buttons on the device
- Optionally connects to a server (ours, or self-hosted) for notifications,
  calendar and remote control, from the CLI or a web interface
- No user accounts: each device is its own small account, protected by its pin
  and a confirmation on the device

## Principles

- **Apps run on the device.** The server provides data, never pixels. Clock,
  alarm and timer must keep working without Wi-Fi or server
- **Configurable on the device.** Most app settings can be changed with the
  buttons; the CLI is a convenience, not a requirement
- **No accounts.** Devices and CLIs are identified by keys. Logging in to a device
  takes its pin *and* a press on the device
- **The server is trusted.** It talks to the device directly, with full access
  (web interface, calendar, maybe OTA). Its key is pinned in the firmware, so a
  fake server can't take over; self-host if you'd rather not trust ours (see
  [Security](#security))
- **Develop on the host.** Apps, drawing and protocol logic are `no_std` crates
  that also run in the simulator and in host tests. The firmware only adds
  hardware

## Architecture

```
  ┌───────┐  USB (always available, no login needed)    ┌───────────────────────┐
  │  CLI  │ ──────────────────────────────────────────► │ device (firmware)     │
  └───────┘                                             │  apps, menu, settings │
      │ Noise over TCP                                  └───────────────────────┘
      ▼                                                             ▲
  ┌──────────────┐  Noise over TCP, opened by the device (NAT)     │
  │    server    │ ─────────────────────────────────────────────────┘
  │ logins, apps │  server sends Requests, device answers
  └──────────────┘
      ▲      ▲
      │      └─ web interface (cookie logins)
      └─ later: HTTP for scripts / CI (send a notification)
```

**One protocol everywhere.** The `Request` / `Response` messages used over USB
are also what travels inside the encrypted connection. The device always
answers; whoever may talk to it asks. Over USB that's the CLI; over the network
it's the server, either forwarding a logged-in CLI's or web user's request, or
on its own behalf (calendar events, notifications).

### Crates

| Crate        | Kind             | What it does                                               |
| ------------ | ---------------- | ---------------------------------------------------------- |
| `core/`      | `no_std`         | everything above the hardware: drawing, input, menus, apps ✅ |
| `protocol/`  | `no_std`         | message types (postcard) for USB config and the server     |
| `firmware/`  | RP2350           | hardware only: driver, pins, USB, Wi-Fi, flash, net tasks ✅ |
| `simulator/` | host             | runs `core` in a window, keyboard as buttons ✅             |
| `cli/`       | host             | `magicbar <device> <command>`: USB or via the server ✅      |
| `server/`    | host             | device connections, logins, forwarding, calendar / CI, web |

Display driver: [galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide),
git dependency pinned by commit. Fork if we need changes.

## Apps

```rust
trait App {
    fn on_event(&mut self, ev: &Event, ctx: &mut Ctx); // buttons, tick, data from server
    fn render(&mut self, now: Instant, fb: &mut impl DrawTarget<Color = Rgb888>);
}
```

- Compiled in, not installable
- **Notifications are an overlay**, not an app: they interrupt whatever is
  showing, then go away (any button dismisses)
- Settings per app, stored in flash, editable on the device and via the CLI

| App           | Needs                      | Notes                                            |
| ------------- | -------------------------- | ------------------------------------------------ |
| Clock         | time, time zone            | first app                                        |
| Alarm         | clock, speaker (synth)     | set on device or CLI; snooze/dismiss on buttons  |
| Timer         | –                          | countdown, progress bar                          |
| Pomodoro      | –                          | work / break cycles, single chime per phase ✅    |
| Notifications | server                     | overlay; queue, history?                         |
| Calendar      | event source               | next event + countdown; see open questions       |
| Status        | server                     | coloured slots: CI, deploys, … (original idea)   |
| On air / busy | CLI or server              | big red light while in a call                    |
| Ambient       | –                          | screensaver (Game of Life, lava lamp), night dim |

## Flows

### Buttons

A–D mean the same everywhere:

| Button | Meaning               |
| ------ | --------------------- |
| A      | next / up / +         |
| B      | previous / down / −   |
| C      | OK / do it            |
| D      | back / cancel         |

|       | Tap                          | Hold                                   |
| ----- | ---------------------------- | -------------------------------------- |
| **C** | the app's action             | the app's "strong" action (confirm, edit, stop) |
| **D** | back / the app's 2nd action  | **the menu**, from any app             |

C belongs to the app; holding D steps out to the system. Inside the menu,
tapping D goes back, so holding D in and tapping D out are symmetric.

The side buttons are system-wide and never reach apps; the manager handles them
whatever is showing:

- **BRIGHT± / VOL±:** 16 steps each, hold to repeat. A level overlay (icon + bar)
  shows on top of everything for 1.5 s. Volume pops at the new level (at most
  every 150 ms, silent at 0). Brightness never goes below the first step.
  Later: long press for auto brightness from the light sensor
- **SLEEP:** display off. While off, the first press of any button only wakes
  it; alerts (timer, alarm) wake it by themselves

Presses are events (`core::input`): `Down` → `Short` or `Long` → `Repeat`… →
`Up`. Long press and repeat timing: `LONG_MS` / `REPEAT_MS` in `core/src/input.rs`.

### States

```
                 alarm or notification arrives (from any state)
                                  │
                                  ▼
 ┌──────────┐  A / B   ┌────────────────────┐
 │ App view │ ───────► │ "TIMER" name slide │ ── 1 s ──► App view (next app)
 └──────────┘          └────────────────────┘
      │  hold D (bar fills along the bottom row)
      ▼
 ┌──────────┐   C   ┌──────────┐   C   ┌────────────┐
 │   Menu   │ ────► │ Submenu  │ ────► │ Edit value │
 │          │ ◄──── │          │ ◄──── │            │
 └──────────┘   D   └──────────┘   D   └────────────┘
      │ D, or 30 s without a press
      ▼
   App view
```

- **App view:** A/B switch apps directly (the name slides in). C is the app's
  main action (hold C: its strong action), D its second one. Hold D for the menu
- **Menu:** one item at a time. The current app's settings come first, then
  `APPS` (order, on/off, home app) and `SYSTEM` (time, time zone, auto
  brightness, Wi-Fi, version)
- **Editing:** A/B change the value (hold to repeat), C confirms, D cancels.
  Times are edited field by field. Nothing is saved until confirmed
- **Overlays beat everything, menus included:**
  - Notification: C dismisses; the press is not passed on
  - Ringing alarm: any short press snoozes, hold C dismisses. Wakes the display
- **Idle:** after N minutes without a press, go back to the home app (clock by
  default)

### What this means for code

- **Input routing order:** alarm → notification → menu → app. An app only sees
  presses nothing above it used. Once something uses a press, it also gets the
  rest of it (repeats, release), so nothing stray leaks underneath
- **Apps get** all of C, and D except holding it. A/B and holding D belong to the
  manager
- **Small in-app edits are fine** (e.g. the timer's duration: hold C, A/B, C to
  save, D to cancel). While editing, the app captures all of A–D. Settings that
  you set once still go in the menu
- **Apps run in the background:** every app is ticked every frame. An app can
  raise an alert, shown as a notification whose sound repeats every 5 s (for at
  most a minute) until dismissed
- **Apps describe their settings; they don't draw menus.** The shared menu
  draws and edits them:

  ```rust
  fn settings(&self) -> &[Setting]; // Toggle("24H"), Choice("DATE", &["OFF", "DMY"]), Time("WAKE")
  ```

- **Menu screens:** browsing shows `LABEL  VALUE` on one line of the 5×8 font
  (10 characters), with position dots on the bottom row. Labels must fit:
  label + space + widest value ≤ 10, checked by tests. Toggles flip on C; other
  values open a large editor (A/B change, C next field / save, D cancel)

## Setup and pairing

### USB

A third USB interface next to the log serial port and the picotool reset
interface: vendor class (`0xff`, subclass `M`), one bulk endpoint each way. The
CLI uses `nusb` (no drivers needed on macOS or Linux).

- **Messages:** `protocol/` crate. `postcard`, COBS-framed (each message ends in
  `0`, so a reader that loses its place recovers at the next one)
- **Conversation:** strictly request → response, CLI first. The device never
  starts one
- **Versioning:** `protocol::VERSION`; the CLI asks for `Info` first and refuses
  a mismatch
- **Settings are generic:** the CLI asks for setting #0, #1, … and gets app,
  label, kind and value; any app's settings work without CLI changes

The CLI addresses a device first: `magicbar <device> <command>`. `usb` is always
there (the board plugged in; `usb:1` etc. if there are several); logging in adds
named devices reached through the server. A few words are reserved for
commands that don't target a device and can't be device names.

| Command                                         | Does                                    |
| ----------------------------------------------- | --------------------------------------- |
| `magicbar <device> info`                        | firmware, protocol, uptime, clock, key  |
| `magicbar <device> settings [app] [label] [v]`  | list / show / change settings           |
| `magicbar <device> time [sync]`                 | compare / set the clock and time zone   |
| `magicbar <device> notify TEXT [--color c]`     | show a notification                     |
| `magicbar <device> logs [--no-follow]`          | log since boot, then follow             |
| `magicbar <device> wifi [set / scan / forget]`  | Wi-Fi                                   |
| `magicbar <device> setup`                       | guided: Wi-Fi + clock                   |
| `magicbar <device> reboot / bootsel`            | restart / USB boot mode                 |
| `magicbar devices`                              | list known devices                      |
| `magicbar login NAME` / `magicbar usb login NAME` | log in with the pin / over USB, no press |
| `magicbar logout NAME`, `magicbar NAME logins`  | log out / list and revoke logins        |

Flashing stays with `picotool` for now. Later idea: embed the UF2 in the CLI,
`bootsel`, and copy it to the drive that appears; no picotool needed.

### Logins (pin + confirmation)

- **Pin:** generated by the server when a device first registers; 8 characters
  without look-alikes (`K7Q2-M9XD`, ~40 bits). The server keeps only a salted hash
  (Argon2); the device keeps the pin to show it under `SYSTEM › PIN`. A new pin
  can be made from the device or the web; that doesn't log anyone out
- **Logging in:** `magicbar login desk` (or the web login page) asks for the pin.
  If right, the device shows `LOGIN? <name>`: **hold C** accepts, **tap D**
  declines, no answer in 2 minutes declines. Wrong pins are rate limited (e.g. 5
  per minute per device)
- **After:** a CLI login is its public key, remembered by the server for that
  device (the CLI proves it on every connection). A web login is a cookie
  (random 256-bit, `HttpOnly`, `Secure`, `SameSite`; the server stores its hash)
- **Expiry:** CLI and web logins expire after 30 days unused
- **Several devices:** one CLI or browser can be logged in to several, each with
  its own pin and confirmation
- **Overview:** `magicbar desk logins` and the web interface list logins (kind,
  name, logged in, last used, last IP; location from GeoIP later) and revoke
  them. `SYSTEM › LOGOUT ALL` on the device drops them all
- **USB shortcut:** `magicbar usb login desk` reads the pin over USB and logs in
  without the press: physical access is proof enough

## Security

- **Transport:** Noise `IK` (X25519, ChaCha20-Poly1305, BLAKE2s) over TCP. The
  device and the CLI know the server's public key and send their own; one layer,
  no WebSocket
- **Keys:** X25519 everywhere. Device key: generated on first boot from the
  RP2350's hardware RNG, kept in flash. CLI key: generated on first use, in
  `~/.config/magicbar/`. Server key: in its config; its public half is built
  into the firmware and the CLI, overridable for self-hosting
- **The server is trusted** with full access to the device: it's the gatekeeper
  for logins, and it serves the web interface, calendar and maybe OTA. Whoever
  controls the server controls its devices. Safeguards: the pinned server key
  (a fake server can't take over), and self-hosting
- **Secrets on the server:** private calendar URLs, CI tokens. Inherent in "the
  server fetches them"; say so in the docs
- **Firmware updates (if ever):** signed with an Ed25519 key that never lives on
  the server, so a server breach can push settings and notifications, but not
  code
- **Possible later: locked mode.** A device setting: while locked, the device
  accepts only notifications, calendar events and status from the server;
  anything else must be signed by a key enrolled over USB (with a counter against
  replays). Not planned now; the envelope can grow an optional signature
- **Known weak spot:** the Wi-Fi password sits in flash unencrypted. Normal for
  this class of device; revisit with RP2350 OTP / secure boot if it matters

**Noise library: `clatter`** on device, server and CLI: `no_std` without a heap
(fixed memory on the device), one implementation everywhere. Only the features
we use (`use-25519`, `use-chacha20poly1305`, `use-blake2`; no post-quantum or
AES). A host test checks it against `snow`, the long-established Rust
implementation, so it follows the spec; `snow` is only a test dependency. Our
own code: a 2-byte length prefix per Noise message on TCP (as the spec
suggests), our `Request` / `Response` inside, key storage.

## Storage

- `sequential-storage` (wear-levelled key-value) on `embassy-rp`'s flash driver
- Holds: Wi-Fi credentials, device key, paired client keys, server address +
  key, time zone, app settings, alarms
- **Flash layout (now):** program in the first 1984 KiB, settings in the next
  64 KiB (0x1F0000..0x200000). Only the first 2 MiB are used, which every board
  has. Reflashing with `cargo run` leaves settings alone (picotool only writes the
  program's sectors)
- **Later:** two app slots (A/B) for updates over the network. Likely needs the
  rest of flash: check whether the Pico 2 W has 4 MiB
- **Keys** are a hash of `APP/LABEL`, so renaming an app or a setting label
  resets that setting to its default

## Time zones

The device keeps its zone as a POSIX TZ string (`core::zone`), e.g. Berlin's
`CET-1CEST,M3.5.0,M10.5.0/3`, which holds the daylight-saving rule in a few bytes.
The device switches between summer and winter time by itself.

- **Where it comes from:** every system zone file (TZif v2+) ends with this
  string. `magicbar time sync` reads it from `/etc/localtime` (or `--zone
  Europe/London`, or a TZ string); the firmware build bakes in the build
  machine's, so a fresh board is right before any sync
- **Saved** as text under `SYS/ZONE`; an older fixed `SYS/UTC` offset still loads
- **On the device:** `SYSTEM › UTC` shows the current offset. Changing it there
  sets a fixed offset and drops the daylight-saving rule; `time sync` brings it
  back
- **Tested** against the system tz database (via Python's `zoneinfo`): Berlin,
  New York, Sydney (summer across New Year), Kolkata (+5:30), Nuuk (odd names,
  switch at "-1 o'clock")

## Phases

### 1. Foundation

- [x] Toolchain, UF2 flashing without BOOTSEL, USB log
- [x] Display driver (galactic-unicorn-oxide)
- [x] `scene`: slots, scrolling text, animations, host tests
- [x] Simulator
- [x] Firmware showing demo scenes

### 2. Local device (no network)

- [x] Button handling: debounce, short/long press, repeat, hold progress
- [x] `App` trait, app manager (A/B switching, name slide), notification overlay
  (menu is a stub until the settings menu exists)
- [x] Simulator runs the app manager
- [x] Placeholder apps: Status (demo slots), Life (ambient)
- [x] Clock app: `HH:MM:SS`, date on C. Time from the build (board) or the
  Mac (simulator) until the CLI can set it
- [x] Time zones with daylight saving (POSIX TZ strings, `magicbar time sync`)
- [x] Timer app: C start/pause, D reset, hold C to edit the duration with A/B.
  Chimes in the background (first sound: synth notes from `core::sound`)
- [x] Alarm app: `ON`, `TIME`, `DAYS`, `SNOOZE` in the menu; takes over screen
  and buttons while ringing (any short press snoozes, hold C dismisses); volume ramps
  from 30 % even when muted; gives up after 10 minutes. After snooze/dismiss
  the alarm app comes to the front; hold C there stops a snooze
- [x] On-device settings menu: app settings, then `SYSTEM` (time, date, UTC
  offset). Clock has `SECS` and `24H`. Not saved across reboots until flash
- [x] Settings in flash (`core::persist`): every menu setting plus time zone,
  brightness, volume; written 3 s after the last change; the time every minute.
  64 KiB at 0x1F0000 (end of the first 2 MiB)
- [x] `protocol/` + USB config interface
- [x] `cli/`: `info`, `settings`, `time [sync]`, `notify`, `logs`, `reboot`,
  `bootsel` (Wi-Fi in phase 3; flashing via picotool)
- [x] `magicbar logs` with history from boot: the device keeps the last 8 KiB of
  log in RAM (`core::logring`); read over the protocol (v3), serial port still live

### 3. Network

Wi-Fi: `cyw43` + `cyw43-pio` 0.10 (built on embassy-rp 0.10, like the display
driver) on PIO1, DMA channel 3. The chip's own firmware (~230 KiB) is built in.
2.4 GHz networks only.

- [x] **3a Bring-up:** chip firmware, join a network given at build time (dev
  only), DHCP, log the IP. Display, audio and USB keep working
- [x] **3b Credentials:** one network, stored in flash (unencrypted; the CLI can
  set but never read the password). Wi-Fi manager with retry (1 s → 60 s, pure
  logic in `core`). Protocol v4: `magicbar wifi`, `wifi set`, `wifi scan`,
  `wifi forget`, `magicbar setup` (Wi-Fi + time)
- [x] **3c Network app:** shows Wi-Fi state, network, IP, signal; later the server
  connection. Status is plain data in `core`, filled in by the firmware
- [x] **3d Network time:** SNTP (`pool.ntp.org`) once connected, then every 6 h;
  failures retry after 1 min, slowing to 1 h. Kept as an option (`SYSTEM › NTP`,
  on by default) for boards that never connect to a server. Replies must echo a
  random value (stops blind spoofing; plain NTP can't stop someone on the LAN)

### 4. Server

- [x] **A Keys and CLI shape:** device key (hardware RNG, flash), CLI key, CLI
  device list, `magicbar <device> <command>` with `usb`, key in `info`
- [x] **B Server skeleton:** `server/` crate; device connects with Noise `IK`
  (`clatter`, checked against `snow`); CLI connects; server forwards requests
  (`magicbar desk info` over the network). Logins so far via the USB shortcut
  (`magicbar usb login desk`: the device vouches for the CLI over its own link).
  `magicbar usb server set` (USB only). Network app shows the server link. The
  pin moves to C
- [x] **C Logins:** login code `XXXX-XXXX-XXXX` (4 characters find the device,
  8 secret; the server keeps an Argon2 hash; no `0 O 1 I`), shown in the Network
  app. `magicbar login desk CODE` → `LOGIN? laptop` on the device (hold C yes,
  tap D no, 2 min) → saved. 5 wrong codes per device per minute. `magicbar desk
  logins`, `magicbar desk logout WHO`, `magicbar logout desk`. Menu `SYSTEM ›
  LOGOUT ALL` and `CODE NEW` (say `NO SERVER` when not connected). 30-day expiry
- [ ] **D Calendar:** server fetches iCal links, expands repeats, sends the next
  24 h (≤ 20 events) when they change; device Calendar app shows the next event
  and makes its own reminders (work offline). Events in RAM first
- [ ] **E More:** web interface (cookie logins, login list), CI status, HTTP
  notify for scripts

### 5. Later

- [ ] Signed firmware updates (A/B), signing key off the server
- [ ] Locked mode (see Security)

## Open questions

- **Messages to an offline device:** does the server queue notifications? For
  how long?
- **Abuse on a public server:** rate limits per device and per login, beyond the
  pin limit
- **Web login details:** the login page flow, cookies across several devices
- **Calendar:** events in flash too (reminders after an offline reboot)?
- **Scripts / CI sending notifications:** HTTP with a per-device token? Issued
  how?

## Decision log

- Rust and Embassy on the Galactic Unicorn (Pico 2 W)
- Use galactic-unicorn-oxide as the display driver, pinned git dep
- Simulator on the host (`minifb`), shared `no_std` drawing code
- Scope: general-purpose app firmware, not CI-only
- Works offline, apps configurable on the device and via CLI
- Public relay server, no accounts. Identity by key pair
- Encrypted transport, server key built in (Noise proposed)
- No extra hardware (sensors, RTC) for now
- Apps live in the shared `core` crate (not their own crate, not the firmware),
  so the simulator runs them. `scene` became `core`
- Flows: A/B/C/D = prev/next/OK/back everywhere, direct A/B app switching,
  hold C for the menu, apps declare settings and a shared menu edits them
- Swapped: hold **D** for the menu; hold C is the app's (alarm stop, timer edit)
- Apps may have small in-app edits (capture A–D while editing); one-off settings
  go in the menu
- Sounds are note sequences in `core`; the firmware plays them on the synth
- USB protocol: postcard + COBS framing, request/response only, CLI first
- CLI: `magicbar settings [app] [label] [value]` doubles as list/get/set
- No `magicbar flash` for now: picotool does it
- Time zones are POSIX TZ strings, taken from the system's zone files (protocol v2)
- Wi-Fi: one network, set over USB only; status in a Network app (no indicator)
- SNTP for time, kept as an option (`SYSTEM › NTP`) next to the server
- A = next / + everywhere (apps, menu list, values), B = previous / −. A is the
  top button. A swipes left, B right
- Server design: one Noise layer (`IK`), server trusted with full access (web
  interface, calendar, maybe OTA); X25519 keys; logins = device pin + hold C on
  the device; CLI and web logins expire after 30 days unused
- CLI: `magicbar <device> <command>`, `usb` always there
- Signed commands / "dumb relay": not now; possible later as locked mode with
  USB-only key enrolment
- Noise via `clatter` everywhere (no heap on the device), checked against `snow` in a test
