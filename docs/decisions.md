# Decisions

The decisions that shaped magicbar, oldest first, one line each. A later entry
can replace an earlier one. How things work today is in
[`architecture.md`](architecture.md).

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
- X25519 for the handshake is our own thin layer on `x25519-dalek` 3, not
  `clatter`'s built-in one, which is tied to an older version with a security
  advisory. `snow`, in the tests, gets its primitives from us for the same reason
