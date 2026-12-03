# How magicbar works

What's built, and why it's built that way. For what's next, see the
[roadmap](../README.md#roadmap); for the decisions behind it,
[`decisions.md`](decisions.md); for running a server, [`server.md`](server.md).

```
  ┌──────────┐  USB: always works, no login                ┌─────────────────────┐
  │ magicbar │ ──────────────────────────────────────────► │ board (firmware)    │
  │ (CLI)    │                                             │ apps, menu, settings│
  └──────────┘                                             └─────────────────────┘
       │ Noise over TCP                                               ▲
       ▼                                                              │ Noise over TCP,
  ┌────────────────┐                                                  │ opened by the board
  │ magicbar-server│ ─────────────────────────────────────────────────┘ (works behind NAT)
  │ logins, codes  │  passes logged-in CLIs' requests on
  └────────────────┘
```

## Contents

- [Principles](#principles)
- [Crates](#crates)
- [Apps and input](#apps-and-input)
- [Requests: USB and the server](#requests-usb-and-the-server)
- [The encrypted link](#the-encrypted-link)
- [Keys](#keys)
- [Logins](#logins)
- [Security](#security)
- [Wi-Fi](#wi-fi)
- [Storage](#storage)
- [Time](#time)
- [Versions](#versions)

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

## Crates

| Crate | Runs on | What |
|---|---|---|
| `core` | board, simulator, tests | apps, the app manager, menu, input, drawing, settings, sounds (as notes), time zones, the Wi-Fi trial, flash storage format. `no_std`, no hardware |
| `protocol` | board, CLI, server | the messages ([`Request`, `Response`](../protocol/src/lib.rs)) and the encrypted link ([`link`](../protocol/src/link.rs)). `no_std` |
| `firmware` | board | hardware only: display, buttons, synth, USB, Wi-Fi, flash, the server connection. A separate workspace (target `thumbv8m.main-none-eabihf`) |
| `simulator` | Mac / Linux | runs `core` in a window |
| `cli` | Mac / Linux | `magicbar` |
| `server` | anywhere | `magicbar-server` |

Almost all logic lives in `core` and `protocol`, which is why most of it is tested
on the host (`cargo test --workspace`) and runs in the simulator. The firmware
glues them to the hardware and has no tests of its own; check it on the board.

The display driver is [galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide),
a git dependency pinned to a commit. It uses PIO0 and DMA channels 0–2; Wi-Fi uses
PIO1 and DMA channel 3.

## Apps and input

Apps are compiled in and implement [`App`](../core/src/app.rs): draw, react to
buttons, and get ticked every frame (visible or not), so a timer can go off in the
background. Apps describe their settings ([`Settings`](../core/src/settings.rs));
the shared menu draws and edits them, and the CLI lists and sets them generically.

The **manager** owns the screen and decides who gets each press, in this order:

1. a **ringing alarm** (whatever app is showing)
2. a **login question** from the server
3. a **notification**
4. the **menu**, when open
5. the **app**: A/B switch apps and holding D opens the menu; the rest goes to
   the app

Once something takes a press, it gets the rest of it too (repeats, the release),
so closing a notification never leaks a stray press into the app underneath. The
side buttons (brightness, volume, sleep) are always the system's.

Presses are events: `Down` → `Short` or `Long` (held 500 ms) → `Repeat` (every
50 ms) → `Up`.

## Requests: USB and the server

Everything the CLI can do is a [`Request`](../protocol/src/lib.rs) answered with a
`Response`: info, settings, time, notifications, logs, Wi-Fi, server, reboot.
Settings are generic: the CLI asks for setting 0, 1, 2, … and gets each one's app,
label, kind and value, so new app settings need no CLI changes.

**Over USB** the board has a vendor-class interface (next to the log serial port
and picotool's reset interface). Messages are postcard, COBS-framed (each ends in
a `0` byte). The CLI always asks first; the board answers. No login: physical
access is the proof.

**Through the server** the same requests travel inside the encrypted link:

```
CLI ──Forward{device, request}──► server ──Request{id, request}──► board
CLI ◄──────Response{response}──── server ◄────Response{id, …}────── board
```

The server passes a request on only if:

- the CLI is logged in to that board,
- the request isn't USB-only (`ServerSet`, `AddLogin`, `Bootsel`: changing the
  server or logins, or entering boot mode, takes someone at the board), and
- the board is connected.

The board refuses USB-only requests from the server too, so this doesn't rely on
the server alone. A board answers one request at a time; others queue on the
server. A request waits at most 5 s, counting its time in the queue. One that
runs out of time is dropped, not carried out late.

## The encrypted link

[`protocol::link`](../protocol/src/link.rs): **Noise `IK`**
(`Noise_IK_25519_ChaChaPoly_BLAKE2s`), using
[`clatter`](https://crates.io/crates/clatter), which needs no heap, so the board
and the computers share one implementation. X25519 is ours to supply
([`protocol/src/dh.rs`](../protocol/src/dh.rs), on `x25519-dalek`), so the curve
code is one current version everywhere. A test
([`protocol/tests/reference.rs`](../protocol/tests/reference.rs)) checks the link
against [`snow`](https://crates.io/crates/snow), the long-established Rust
implementation.

- **Handshake:** the board or CLI starts. It knows the server's public key and
  sends its own, encrypted. Two messages, each carrying a small payload:
  `Hello { protocol, role }`, then `Welcome { protocol }`. The prologue
  `magicbar link 1` keeps it apart from anything else using Noise
- **Frames:** every message (the handshake too) is a 2-byte big-endian length,
  then at most 1024 bytes. Inside, postcard
- **Port:** 7700 by default
- **Staying connected:** the server pings each board every 30 s and drops a link
  that's been silent for 75 s; a board gives up after 90 s and reconnects,
  pausing 1 s, 2 s, 4 s, … up to 60 s between tries
- **The board connects out,** so it works behind any home router, with no port
  forwarding

## Keys

All keys are X25519. A **fingerprint** is a short form for people to compare:
the first 4 bytes, `a1b2-c3d4`.

| Whose | Made | Kept |
|---|---|---|
| board | on first start, from the RP2350's hardware random number generator | flash (`SYS/DEVICE_KEY`) |
| CLI | on first use | `~/.config/magicbar/key`, readable only by you |
| server | on first start | `server-data/server.key`, readable only by its user |

The board learns the server's address and public key over USB
(`magicbar usb server set`), and refuses a server without that key. The CLI keeps
the server and its key per board in `devices.toml`.

## Logins

A login is a CLI's public key, kept by the server for one board. There are two
ways in.

**Over USB:** `magicbar usb login desk`. The CLI hands its key to the board, and
the board tells the server, over its own link, that this CLI may use it. Physical
access is the proof. The board must be connected to the server.

**With the login code:** `magicbar login desk 7Q2K-M9XD-4H6P`.

- **The code:** 12 characters from an alphabet without `0 O 1 I`. The first 4 say
  which board; the other 8 (40 bits) are the secret. Typing is forgiving: case,
  dashes and spaces don't matter
- **Where it comes from:** the server makes one when a board connects without one
  (or asks for a new one, `SYSTEM › CODE NEW`). The board keeps it in flash and
  shows it on the Network app's last screen
- **On the server:** only a keyed hash (BLAKE2b, with a key derived from the
  server's secret), so `codes.json` alone isn't enough to work codes out
- **Logging in:** if the code is right, the board shows `LOGIN? laptop`. Hold C
  accepts, tap D declines, and after 2 minutes it's declined. The code alone
  only gets someone as far as that question
- **Wrong codes:** at most 10 failed logins a minute per address (IPv4, or IPv6
  `/64`)

**Afterwards:**

- **Expiry:** logins expire after 30 days unused
- **Equal rights:** every logged-in CLI can list the others (name, when added,
  last used, from where) and log them out: `magicbar desk logins`,
  `magicbar desk logout laptop`
- **On the board:** `SYSTEM › LOGOUT ALL` ends every login. It and `CODE NEW`
  need the server, and say `NO SERVER` when it isn't reachable

## Security

**The server is trusted.** It decides who may use a board, and anything it sends,
the board does (apart from the USB-only requests). Whoever controls the server
controls its boards' settings and notifications. Self-host if that's a concern.

**What protects what:**

- **Impersonating the server** takes its secret key: boards and CLIs check it in
  the handshake
- **Using a board** takes a login: the board's own say-so over USB, or its code
  plus someone at the board accepting
- **Changing a board's server** takes USB, so a compromised server can't hand a
  board over to another
- **Wi-Fi changes from afar** can't strand a board: a network is kept only once
  it works (see [Wi-Fi](#wi-fi))

**Limits on the server, per address:**

- 32 connections open at once
- 5 new boards an hour
- 10 failed logins a minute

**Known weak spots:**

- **Flash isn't encrypted.** The Wi-Fi password and the board's key can be read
  by someone holding the board
- **Network time can be faked on the LAN.** SNTP replies must echo a random
  value, which stops blind spoofing but not someone on the network
- **The firmware isn't signed.** Anyone with USB access can flash anything
  (normal for this kind of board)

## Wi-Fi

The CYW43439 chip, via `cyw43` (PIO1, DMA channel 3). Its firmware (~230 KiB) is
built into the image. One network, 2.4 GHz only. The board rejoins with growing
pauses (1 s … 60 s), and DHCP retries every 2 s (instead of smoltcp's 10 s).

**Changing networks** ([`WifiTrial`](../core/src/net.rs)): when a board that
already has a network is given a new one (over USB or through the server), it
tries the new one first.

- **Kept:** once the board has an address on it, and has reached the server again
  if it was connected before. Only then is it saved to flash
- **Rejected:** if that doesn't happen within 45 s, the board goes back to the
  old network and shows `NEW WIFI FAILED`. `magicbar … wifi set` reports why
  (e.g. `wrong password?`, `server unreachable`)
- **Restarted mid-try:** the board comes back on the old network, still the saved
  one

The first network has nothing to go back to: it's saved at once, and the board
keeps trying it.

## Storage

[`sequential-storage`](https://crates.io/crates/sequential-storage), a
wear-levelled key-value store, in the 64 KiB at flash offset `0x1F0000` (the end
of the first 2 MiB; the program gets the 1984 KiB before it). Reflashing writes
only the program, so settings survive.

**What's kept:**

- every setting
- time zone, Wi-Fi network
- the board's key
- server address and key
- login code
- the time, every minute, so a restart without network starts close

Keys are a hash of `APP/LABEL`, so renaming an app or setting resets that
setting. Changes are written 3 s after the last one, to spare the flash.

The board's log (the last 8 KiB) sits in RAM that survives a restart, so
`magicbar usb logs` still shows what happened before a crash. A panic logs its
message, then restarts the board.

## Time

The board keeps its time zone as a POSIX TZ string, e.g. Berlin's
`CET-1CEST,M3.5.0,M10.5.0/3`. That fits daylight-saving rules into a few bytes, so
the board switches between summer and winter time by itself.

- **Where the zone comes from:** every system zone file ends with this string.
  `magicbar usb time sync` (and `setup`) take it from this computer, or
  `--zone Europe/London`
- **A new board** shows a pulsing `--:--` until it's told the time: by network
  time, `setup` or `time sync`. After that it keeps it, saved to flash every
  minute, across restarts and reflashing
- **Network time:** SNTP from `pool.ntp.org` once connected, then every 6 h
  (`SYSTEM › NTP`, on by default)
- **`SYSTEM › UTC` on the board** sets a fixed offset, dropping the
  daylight-saving rule until the next `time sync`

## Versions

The firmware knows its version and the commit it was built from (`3f9c2e1`, or
`3f9c2e1-dirty` with changes not committed); `magicbar usb info` shows both.

`protocol::VERSION` (now 8) covers both the USB messages and the server link. The
CLI checks it against the board's (`Info`), and the server checks it in every
handshake. Firmware, CLI and server must have the same version: update them
together. The history is in [`protocol/src/lib.rs`](../protocol/src/lib.rs).
