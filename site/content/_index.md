+++
title = "An instrument for the desk."
template = "index.html"

[extra]
lede = "Firmware for the Pimoroni Galactic Unicorn. It keeps time, runs your timers, and shows the messages your scripts send it, in a soft, slow-fading glow."
panel_text = "LUNCH WITH JO 12:30"
figure_caption = "Fig. 1 — Display, 53 × 11"
figure_legend = "A. Time · B. Seconds trace · C. Messages"

functions = [
  { name = "Clock", desc = "Afterglow on every digit, so changes feel analog rather than digital.", tag = "Default" },
  { name = "Alarm", desc = "Set from the panel buttons or the command line. Snooze with any button, hold C to stop.", tag = "Built in" },
  { name = "Timer", desc = "Counts down with a shrinking bar, and chimes when it's done.", tag = "Built in" },
  { name = "Pomodoro", desc = "Work and break rounds. The round you're in breathes along the top.", tag = "Built in" },
  { name = "Network", desc = "Wi-Fi and server at a glance, and the code to log in from anywhere.", tag = "Built in" },
  { name = "Life", desc = "Conway's Game of Life, for idle hours.", tag = "Built in" },
  { name = "Yours", desc = "Write an app; the server will pass its messages through unread.", tag = "Coming" },
]

signals = [
  { label = "2.1 Notifications", text = "Push a message with one command, over USB or from anywhere through the server. A plain HTTP endpoint is coming.", code = "$ magicbar desk notify \"Oven is preheated\"" },
  { label = "2.2 Calendar · coming", text = "Hand the server an iCal link. Upcoming events arrive on the panel shortly before they start." },
]

install = [
  { mark = "A", name = "Web installer", text = "WebUSB in Chrome or Edge. Flashes the firmware, with nothing to install." },
  { mark = "B", name = "Command line", text = "Flash, set up and control it over USB, or through the server once logged in." },
  { mark = "C", name = "Remote login", text = "Log in once with the code the board shows, then reach it from anywhere." },
]
+++
