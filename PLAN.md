# magicbar plan

A living document: edit freely. Decisions go in the log at the bottom, open
questions in their own section.

## What it is

General-purpose firmware for the Pimoroni Galactic Unicorn (Pico 2 W / RP2350),
in Rust with Embassy. It runs a set of built-in apps (clock, alarm, timer,
notifications, calendar, …) on the 53×11 LED matrix.

- Flash the UF2, run `magicbar setup`, done
- Fully usable offline: USB setup plus the buttons on the device
- Optionally connects to a public relay server for notifications and data
- Anyone can run it: no accounts, devices and clients are identified by keys

## Principles

- **Apps run on the device.** The server provides data, never pixels. Clock,
  alarm and timer must keep working without Wi-Fi or server
- **Configurable on the device.** Most app settings can be changed with the
  buttons; the CLI is a convenience, not a requirement
- **No accounts.** Identity is a key pair. Pairing is explicit and local
- **Don't trust the server more than needed.** It routes messages; ideally it
  can't read or forge them (see [Security](#security))
- **Develop on the host.** Apps, drawing and protocol logic are `no_std` crates
  that also run in the simulator and in host tests. The firmware only adds
  hardware

## Architecture

```
            USB (setup, pairing, config)
  ┌───────┐ ─────────────────────────────► ┌──────────────────────────┐
  │  CLI  │                                │ device (firmware)        │
  └───────┘                                │  apps ─ app manager      │
      │                                    │  scene/gfx ─ driver      │
      │ encrypted (Noise)                  │  settings in flash       │
      ▼                                    └──────────────────────────┘
  ┌──────────────┐   encrypted (Noise), device-initiated TCP  ▲
  │ relay server │ ───────────────────────────────────────────┘
  └──────────────┘
      ▲
      │ HTTP: scripts, CI, webhooks, … (send a notification)
```

### Crates

| Crate        | Kind             | What it does                                               |
| ------------ | ---------------- | ---------------------------------------------------------- |
| `scene/`     | `no_std`         | drawing primitives: slots, scrolling text, animations ✅    |
| `apps/`      | `no_std`         | `App` trait, app manager, the apps themselves              |
| `protocol/`  | `no_std`         | message types (postcard) for USB config and the server     |
| `firmware/`  | RP2350           | hardware: driver, buttons, USB, Wi-Fi, flash, net tasks ✅  |
| `simulator/` | host             | runs `apps/` in a window, keyboard as buttons ✅            |
| `cli/`       | host             | `magicbar` command: setup, pairing, config, flashing       |
| `server/`    | host             | relay: holds device connections, delivers messages         |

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
| Timer         | –                          | countdown / Pomodoro, progress bar               |
| Notifications | server                     | overlay; queue, history?                         |
| Calendar      | event source               | next event + countdown; see open questions       |
| Status        | server                     | coloured slots: CI, deploys, … (original idea)   |
| On air / busy | CLI or server              | big red light while in a call                    |
| Ambient       | –                          | screensaver (Game of Life, lava lamp), night dim |

### Buttons (draft)

| Button          | Does                                        |
| --------------- | ------------------------------------------- |
| A / B           | previous / next app                         |
| C / D           | app actions (e.g. start timer, edit)        |
| any             | dismiss notification, snooze alarm          |
| BRIGHT+ / −     | brightness (long press: auto from sensor)   |
| VOL+ / −        | volume                                      |
| SLEEP           | display off / on                            |

On-device settings need a small menu system: select field, change value,
confirm. Worth designing once and reusing in every app.

## Setup and pairing

### USB

A third USB interface next to the log serial port and the picotool reset
interface: vendor class, bulk endpoints, `postcard` frames. The CLI uses
`nusb` (no drivers needed on macOS).

| Command                         | Does                                        |
| ------------------------------- | ------------------------------------------- |
| `magicbar info`                 | device ID, firmware version, public key     |
| `magicbar setup`                | guided: Wi-Fi, time zone, server, pairing   |
| `magicbar wifi scan` / `set`    | networks, credentials                       |
| `magicbar time set`             | set the clock without a network             |
| `magicbar alarm add` / `list`   | alarms                                      |
| `magicbar server set`           | use another relay (address + public key)    |
| `magicbar pair`                 | trust this CLI (see below)                  |
| `magicbar flash <uf2>`          | reboot to BOOTSEL and flash                 |
| `magicbar logs`                 | follow the log                              |

### Pairing (draft)

- Every device and every CLI install has its own key pair, made on first use
- **Over USB:** `magicbar pair` exchanges public keys. The device stores the
  CLI's key as trusted. Physical access is the proof
- **Remote (later):** the CLI asks via the server; the device shows a short
  code and you confirm with a button. Lets a second laptop or phone pair
  without a cable
- A paired client can then talk to the device through the server, from
  anywhere

## Security

- **Transport:** Noise (IK or XK; X25519, ChaCha20-Poly1305, BLAKE2s) over one
  long-lived TCP connection that the device opens. Works behind NAT
- **Server key:** the default relay's public key is built into the firmware;
  `server set` overrides it for self-hosting
- **Device identity:** key pair generated on first boot from the RP2350's
  hardware RNG, kept in flash. The server knows devices only by public key
- **No accounts, so who may send to a device?** Proposal: the device itself
  decides. It keeps the list of paired client keys and only accepts messages
  signed by one of them. The server just routes by device key, so a
  compromised server can't forge messages
- **Sending notifications from scripts / CI:** needs a credential that a paired
  client issues, e.g. a token scoped to "notifications for this device".
  Details open
- **Firmware updates (later):** images signed with Ed25519; the device only
  installs what verifies
- **Time** comes from the server over the encrypted channel (not plain NTP);
  set by the CLI when offline
- **Known weak spot:** the Wi-Fi password sits in flash unencrypted. Normal for
  this class of device; revisit with RP2350 OTP / secure boot if it matters

Crates to evaluate: `snow` (Noise, needs `alloc`: fine with a small heap),
`ed25519-dalek`, `x25519-dalek`, `chacha20poly1305` (all `no_std`).

## Storage

- `sequential-storage` (wear-levelled key-value) on `embassy-rp`'s flash driver
- Holds: Wi-Fi credentials, device key, paired client keys, server address +
  key, time zone, app settings, alarms
- **Flash layout:** reserve the settings sectors at the end of flash and shrink
  `FLASH` in `memory.x`. Plan room for two app slots (A/B) now so updates over
  the network are possible later without reflashing by hand
- Check: `memory.x` says 2 MB; the Pico 2 W should have 4 MB

## Time zones

The device needs local time for clock, alarm and calendar. Store a POSIX TZ
string (e.g. `CET-1CEST,M3.5.0,M10.5.0/3`), which encodes DST rules in a few
bytes. The CLI turns `Europe/Berlin` into that string.

## Phases

### 1. Foundation

- [x] Toolchain, UF2 flashing without BOOTSEL, USB log
- [x] Display driver (galactic-unicorn-oxide)
- [x] `scene`: slots, scrolling text, animations, host tests
- [x] Simulator
- [x] Firmware showing demo scenes

### 2. Local device (no network)

- [ ] `apps/` crate: `App` trait, app manager, notification overlay
- [ ] Button handling: debounce, short/long press, events
- [ ] Simulator runs the app manager
- [ ] Clock app (time set by CLI for now)
- [ ] Timer app
- [ ] Alarm app with sound, snooze, dismiss
- [ ] On-device settings menu
- [ ] Settings in flash (`sequential-storage`), flash layout
- [ ] `protocol/` + USB config interface
- [ ] `cli/`: `info`, `time set`, `alarm`, `wifi set`, `flash`

### 3. Network

- [ ] Wi-Fi (`cyw43` on PIO1, DMA channel 3), reconnects
- [ ] Device key pair, `magicbar pair` over USB
- [ ] `server/`: Noise listener, device registry by key, routing
- [ ] Device ↔ server connection, time sync
- [ ] Notifications end to end (`POST /notify` → device)

### 4. Integrations and updates

- [ ] Calendar app and event source
- [ ] Status app and a CI source
- [ ] Remote pairing with on-device confirmation
- [ ] Signed firmware updates (A/B)

## Open questions

- **Device identity key type:** Ed25519 (signing) or X25519 (Noise)? One key
  can be converted to the other, but separate keys are cleaner
- **Notification senders:** how does a script or CI job get permission to
  notify a device without accounts? Scoped tokens issued by a paired client?
- **Calendar source:** who fetches the calendar?
  - the server fetches a private ICS URL (simple, but the server sees it)
  - the CLI or a small agent on your machine fetches it and pushes events
    (private, but needs that machine running)
  - the device fetches ICS over HTTPS itself (heavy for a microcontroller)
- **Server transport:** raw TCP, or WebSocket so it can sit behind ordinary
  HTTP proxies and hosting?
- **Messages to an offline device:** does the server queue them? For how long?
- **Abuse:** a public relay needs rate limits per device / sender key
- **Remote pairing flow:** code shown on the device and typed into the CLI, or
  the other way round?

## Decision log

- Rust and Embassy on the Galactic Unicorn (Pico 2 W)
- Use galactic-unicorn-oxide as the display driver, pinned git dep
- Simulator on the host (`minifb`), shared `no_std` drawing code
- Scope: general-purpose app firmware, not CI-only
- Works offline, apps configurable on the device and via CLI
- Public relay server, no accounts. Identity by key pair
- Encrypted transport, server key built in (Noise proposed)
- No extra hardware (sensors, RTC) for now
