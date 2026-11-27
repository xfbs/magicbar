+++
title = "Sending messages"
weight = 2
+++

A message scrolls across the panel until you press C. Send one from the command
line, over USB or through a server.

## From the command line

```
$ magicbar usb notify "Standup in 5"
$ magicbar desk notify "Build failed" --color red
```

`usb` is the board plugged in; `desk` is a board you've logged in to through a
server (see [Installation](@/docs/installation.md)). Colours are names (`red`,
`green`, …) or `#rrggbb`.

{{ <panel text="STANDUP IN 5" /> }}

## From scripts

Anything that can run a command can send a message: a CI job, a cron job, a shell
alias. A plain HTTP endpoint, with a token per board, is coming, so scripts won't
need the command.

## From your calendar

Coming: hand the server an iCal link, and upcoming events arrive on the panel
shortly before they start.

## Your own messages

Coming: apps of your own get their own messages, which the server passes through
unread, so adding one needs no change to the server.
