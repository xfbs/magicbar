# Running a server

`magicbar-server` lets boards be reached from anywhere: boards connect to it,
CLIs log in through it. It's one small program with no database and no
configuration file, and needs little memory or CPU, so a small VM is plenty.
How it fits in: [architecture](architecture.md#requests-usb-and-the-server).

## Install

Download `magicbar-server` for Linux (x86_64 or aarch64) from the
[latest release](https://github.com/xfbs/magicbar/releases/latest). It's a single
static program: it runs on any Linux, with nothing to install beside it.

Or build it, on the machine it will run on or one with the same OS and CPU:

```sh
cargo build --release -p magicbar-server
# → target/release/magicbar-server
```

## Run

```sh
magicbar-server --listen 0.0.0.0:7700 --data /var/lib/magicbar
```

| Flag | Default | What |
|---|---|---|
| `--listen` | `0.0.0.0:7700` | where boards and CLIs connect (TCP) |
| `--data` | `server-data` (relative to where it's started) | where the key, logins and codes are kept |

On start it prints its public key, and the command to point a board at it:

```
magicbar server on 0.0.0.0:7700
key 3f1a-9c2e  3f1a9c2e…
point a board at it: magicbar usb server set HOST:7700 3f1a9c2e…
```

Then, with each board on USB:

```sh
magicbar usb server set magicbar.example.org:7700 <KEY>
magicbar usb login desk
```

**Use a DNS name rather than an IP address** if you can. The board stores the
address, and changing it later takes USB.

Open **TCP 7700** (or your `--listen` port) for incoming connections. That's the
only port. Boards connect out to the server, so nothing needs opening where the
boards are.

### As a systemd service

```ini
# /etc/systemd/system/magicbar.service
[Unit]
Description=magicbar server
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/magicbar-server --listen 0.0.0.0:7700 --data /var/lib/magicbar
DynamicUser=yes
StateDirectory=magicbar
Restart=always
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl enable --now magicbar
journalctl -u magicbar -f          # the log
```

## Data

Everything is in the `--data` directory:

| File | What | If lost |
|---|---|---|
| `server.key` | the server's secret key (32 bytes, readable only by its user) | **every board must be pointed at the new key over USB, and every CLI logs in again**. Back it up, and keep it secret: whoever has it can pretend to be the server |
| `logins.json` | which CLIs may use which boards: names, when added, last used, from which address | everyone logs in again |
| `codes.json` | each board's login code, as a keyed hash, and when the board was last seen | boards get new codes when they next connect |

Files are written whole and then renamed into place, so a crash never leaves half
a file. **To move the server,** stop it, copy the directory, and start it
elsewhere. If the address changes and boards use an IP address rather than a
name, each needs `magicbar usb server set` again.

## Housekeeping

The server does this by itself:

- **Logins** unused for 30 days expire
- **Login codes** of boards not seen for 90 days are deleted, once a day and at
  start. A board that comes back gets a new code
- **Idle CLI connections** are closed after 5 minutes

## Limits

Per address (an IPv4 address, or an IPv6 `/64`):

| What | Limit | When it's hit |
|---|---|---|
| open connections | 32 | the next one is closed at once |
| new boards (keys the server hasn't seen) | 5 an hour | the board is disconnected, and retries every minute or so |
| failed logins (wrong or unknown codes) | 10 a minute | the CLI says `too many failed logins from here`, even for a right code |

The limits are constants near the top of
[`server/src/lib.rs`](../server/src/lib.rs).

**Don't put a reverse proxy in front.** The limits go by the address a
connection comes from. Behind a proxy, every connection would come from the proxy,
and one person's wrong codes would lock everyone out.

## The log

On standard error, one line per event, with Unix time:

```
[1795689000] device a1b2-c3d4 connected from 203.0.113.7:51234
[1795689012] 198.51.100.4:40112: right code for device a1b2-c3d4; asking on the device
[1795689019] device a1b2-c3d4: login for CLI 77e0-5b1c (laptop) accepted
[1795689920] device a1b2-c3d4 gone: silent for 76 s
```

## Upgrading

Server, firmware and CLI must speak the same protocol version
([versions](architecture.md#versions)). After an upgrade that changes it:

- **Boards with older firmware** can't connect. They show `server version
  differs` in the Network app, and the server logs `speaks protocol 6, we speak
  7`. Flash them over USB
- **Older CLIs** get the same message from the server

The data files carry over. A new server may need to replace older login codes,
as when the codes moved from Argon2 to keyed BLAKE2b: boards then get new codes
when they connect, and logins stay.

## What the server can do

It's trusted: it decides who may log in, and it can change any setting on its
boards, send them notifications, and read their logs. The exceptions take
someone with the board on USB: changing which server the board uses, and
entering USB boot mode. Run your own if you'd rather not trust someone else's.
See [security](architecture.md#security).
