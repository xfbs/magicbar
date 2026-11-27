// <led-panel mode="cycle|clock|text" text="HELLO" [interactive]></led-panel>
// A 53 × 11 dot-matrix preview of the Galactic Unicorn.
// The afterglow is pure CSS (see .led-px in site.css): dots switch on fast and fade out slowly.
//
// With `interactive`, the panel loads the board's real code (magicbar-core in
// WebAssembly, /panel/, built from ../panel/) and hands over to it: the real apps,
// with buttons and keys. The preview below stays if that can't load, and with
// reduced motion.

(function () {
  const W = 53, H = 11;

  // 5×7 glyphs (some narrower). '#' = lit. ';' is a blank colon, used for the blinking clock.
  const G = {
    '0': ['.###.', '#...#', '#..##', '#.#.#', '##..#', '#...#', '.###.'],
    '1': ['..#..', '.##..', '..#..', '..#..', '..#..', '..#..', '.###.'],
    '2': ['.###.', '#...#', '....#', '...#.', '..#..', '.#...', '#####'],
    '3': ['#####', '...#.', '..#..', '...#.', '....#', '#...#', '.###.'],
    '4': ['...#.', '..##.', '.#.#.', '#..#.', '#####', '...#.', '...#.'],
    '5': ['#####', '#....', '####.', '....#', '....#', '#...#', '.###.'],
    '6': ['..##.', '.#...', '#....', '####.', '#...#', '#...#', '.###.'],
    '7': ['#####', '....#', '...#.', '..#..', '.#...', '.#...', '.#...'],
    '8': ['.###.', '#...#', '#...#', '.###.', '#...#', '#...#', '.###.'],
    '9': ['.###.', '#...#', '#...#', '.####', '....#', '...#.', '.##..'],
    'A': ['.###.', '#...#', '#...#', '#####', '#...#', '#...#', '#...#'],
    'B': ['####.', '#...#', '#...#', '####.', '#...#', '#...#', '####.'],
    'C': ['.###.', '#...#', '#....', '#....', '#....', '#...#', '.###.'],
    'D': ['####.', '#...#', '#...#', '#...#', '#...#', '#...#', '####.'],
    'E': ['#####', '#....', '#....', '####.', '#....', '#....', '#####'],
    'F': ['#####', '#....', '#....', '####.', '#....', '#....', '#....'],
    'G': ['.###.', '#...#', '#....', '#.###', '#...#', '#...#', '.####'],
    'H': ['#...#', '#...#', '#...#', '#####', '#...#', '#...#', '#...#'],
    'I': ['###', '.#.', '.#.', '.#.', '.#.', '.#.', '###'],
    'J': ['..###', '...#.', '...#.', '...#.', '...#.', '#..#.', '.##..'],
    'K': ['#...#', '#..#.', '#.#..', '##...', '#.#..', '#..#.', '#...#'],
    'L': ['#....', '#....', '#....', '#....', '#....', '#....', '#####'],
    'M': ['#...#', '##.##', '#.#.#', '#.#.#', '#...#', '#...#', '#...#'],
    'N': ['#...#', '#...#', '##..#', '#.#.#', '#..##', '#...#', '#...#'],
    'O': ['.###.', '#...#', '#...#', '#...#', '#...#', '#...#', '.###.'],
    'P': ['####.', '#...#', '#...#', '####.', '#....', '#....', '#....'],
    'Q': ['.###.', '#...#', '#...#', '#...#', '#.#.#', '#..#.', '.##.#'],
    'R': ['####.', '#...#', '#...#', '####.', '#.#..', '#..#.', '#...#'],
    'S': ['.####', '#....', '#....', '.###.', '....#', '....#', '####.'],
    'T': ['#####', '..#..', '..#..', '..#..', '..#..', '..#..', '..#..'],
    'U': ['#...#', '#...#', '#...#', '#...#', '#...#', '#...#', '.###.'],
    'V': ['#...#', '#...#', '#...#', '#...#', '#...#', '.#.#.', '..#..'],
    'W': ['#...#', '#...#', '#...#', '#.#.#', '#.#.#', '#.#.#', '.#.#.'],
    'X': ['#...#', '#...#', '.#.#.', '..#..', '.#.#.', '#...#', '#...#'],
    'Y': ['#...#', '#...#', '.#.#.', '..#..', '..#..', '..#..', '..#..'],
    'Z': ['#####', '....#', '...#.', '..#..', '.#...', '#....', '#####'],
    ':': ['.', '.', '#', '.', '#', '.', '.'],
    ';': ['.', '.', '.', '.', '.', '.', '.'],
    '!': ['#', '#', '#', '#', '#', '.', '#'],
    '.': ['.', '.', '.', '.', '.', '.', '#'],
    '-': ['...', '...', '...', '###', '...', '...', '...'],
    ' ': ['..', '..', '..', '..', '..', '..', '..'],
  };

  // Turn a string into an array of column bitmasks (bit y = row y lit).
  function columns(str) {
    const cols = [];
    [...str].forEach((ch, i) => {
      const g = G[ch] || G[' '];
      if (i) cols.push(0);
      for (let x = 0; x < g[0].length; x++) {
        let m = 0;
        for (let y = 0; y < 7; y++) if (g[y][x] === '#') m |= 1 << y;
        cols.push(m);
      }
    });
    return cols;
  }

  const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

  // The real code, and the board's buttons as on the hardware (on its back):
  // [icon, name, description], left side then right side. Icons are SVG paths on
  // a 24 × 24 grid, drawn in the button's text colour.
  const PANEL_MODULE = '/panel/magicbar-panel.js';
  const SPEAKER = 'M4 9.5v5h3.5L12 18V6L7.5 9.5z';
  const LEFT_BUTTONS = [
    ['M12 19V5M6.5 10.5 12 5l5.5 5.5', 'a', 'Up: next app (A)'],
    ['M12 5v14M6.5 13.5 12 19l5.5-5.5', 'b', 'Down: previous app (B)'],
    ['M5 12h14M13.5 6.5 19 12l-5.5 5.5', 'c', "OK: the app's button, hold for its other action (C)"],
    ['M19 12H5M10.5 6.5 5 12l5.5 5.5', 'd', 'Back, hold for the menu (D)'],
  ];
  const RIGHT_BUTTONS = [
    [`${SPEAKER}M15.5 9.5 19 7.5M16 12h4M15.5 14.5l3.5 2`, 'volume-up', 'Louder (+)'],
    [`${SPEAKER}M16 12h3.5`, 'volume-down', 'Quieter (−)'],
    ['M4 9h6l-6 7h6M14 5h5l-5 6h5', 'sleep', 'Sleep: display off and on (S)'],
    [
      'M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 1 0 0-7M12 2.5v2.5M12 19v2.5M2.5 12H5M19 12h2.5' +
        'M5.3 5.3 7 7M17 17l1.7 1.7M5.3 18.7 7 17M17 7l1.7-1.7',
      'brightness-up', 'Brighter (↑)',
    ],
    [
      'M12 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 1 0 0-5M12 5.5v.5M12 18v.5M5.5 12h.5M18 12h.5' +
        'M7.4 7.4l.35.35M16.25 16.25l.35.35M7.4 16.6l.35-.35M16.25 7.75l.35-.35',
      'brightness-down', 'Dimmer (↓)',
    ],
  ];
  const icon = (path) =>
    `<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" ` +
    `stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="${path}"/></svg>`;
  const KEYS = {
    a: 'a', b: 'b', c: 'c', d: 'd', s: 'sleep',
    '+': 'volume-up', '=': 'volume-up', '-': 'volume-down',
    ArrowUp: 'brightness-up', ArrowDown: 'brightness-down',
  };

  class LedPanel extends HTMLElement {
    static get observedAttributes() { return ['mode', 'text']; }

    connectedCallback() {
      if (!this.dots) {
        const grid = document.createElement('div');
        grid.className = 'led-grid';
        grid.setAttribute('aria-hidden', 'true');
        this.dots = [];
        for (let i = 0; i < W * H; i++) {
          const d = document.createElement('div');
          d.className = 'led-px';
          grid.appendChild(d);
          this.dots.push(d);
        }
        // The black frame around the dots (buttons, if any, go beside it).
        this.frame = document.createElement('div');
        this.frame.className = 'led-frame';
        this.frame.appendChild(grid);
        this.appendChild(this.frame);
        this.setAttribute('role', 'img');
      }
      this.tick = 0;
      this.draw();
      this.timer = setInterval(() => { this.tick++; this.draw(); }, 110);
      if (this.hasAttribute('interactive') && !reduceMotion.matches && !this.live) this.goLive();
    }

    disconnectedCallback() { clearInterval(this.timer); }

    attributeChangedCallback() { if (this.dots && !this.live) this.draw(); }

    // Hand over to the real code, if it loads.
    async goLive() {
      let panel;
      try {
        const module = await import(PANEL_MODULE);
        await module.default();
        panel = new module.Panel(Date.now(), -new Date().getTimezoneOffset(), performance.now());
      } catch (e) {
        console.info('led-panel: the preview stays (the real panel did not load)', e);
        return;
      }
      clearInterval(this.timer);
      this.live = panel;
      this.classList.add('live');
      this.dots.forEach((d) => { d.className = 'led-px'; });
      this.shown = new Int32Array(W * H).fill(-1);
      this.setAttribute('role', 'group');
      this.setAttribute('aria-label', 'A magicbar you can try: the board\'s own apps, with its buttons');
      this.addButtons();
      const frame = (t) => {
        if (!this.isConnected) return;
        this.paint(panel.frame(t));
        requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
    }

    // The board's colours onto the dots (unlit: the CSS dot colour).
    paint(rgb) {
      for (let i = 0; i < W * H; i++) {
        const r = rgb[3 * i], g = rgb[3 * i + 1], b = rgb[3 * i + 2];
        const key = r | (g << 8) | (b << 16);
        if (key === this.shown[i]) continue;
        this.shown[i] = key;
        const d = this.dots[i];
        if (key === 0) {
          d.style.background = '';
          d.style.boxShadow = '';
        } else {
          const glow = Math.max(r, g, b) / 255 * 0.55;
          d.style.background = `rgb(${r} ${g} ${b})`;
          d.style.boxShadow = `0 0 6px 1px rgb(${r} ${g} ${b} / ${glow.toFixed(2)})`;
        }
      }
    }

    // The buttons beside the frame, as on the board: left and right.
    addButtons() {
      const side = (buttons, where) => {
        const g = document.createElement('div');
        g.className = `led-buttons led-buttons-${where}`;
        for (const [path, name, title] of buttons) {
          const b = document.createElement('button');
          b.type = 'button';
          b.innerHTML = icon(path);
          b.title = title;
          b.setAttribute('aria-label', title);
          const hold = (down) => () => { this.live.set_button(name, down); b.classList.toggle('held', down); };
          b.addEventListener('pointerdown', (e) => { b.setPointerCapture(e.pointerId); hold(true)(); });
          for (const end of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(end, hold(false));
          b.addEventListener('contextmenu', (e) => e.preventDefault()); // long press on phones
          g.appendChild(b);
        }
        return g;
      };
      this.insertBefore(side(LEFT_BUTTONS, 'left'), this.frame);
      this.appendChild(side(RIGHT_BUTTONS, 'right'));

      // Keys, while the panel has focus.
      this.tabIndex = 0;
      const key = (down) => (e) => {
        const name = KEYS[e.key.length === 1 ? e.key.toLowerCase() : e.key];
        if (!name || e.repeat || e.metaKey || e.ctrlKey || e.altKey) return;
        e.preventDefault();
        this.live.set_button(name, down);
      };
      this.addEventListener('keydown', key(true));
      this.addEventListener('keyup', key(false));
      this.addEventListener('blur', () => Object.values(KEYS).forEach((n) => this.live.set_button(n, false)));
    }

    draw() {
      const mode = this.getAttribute('mode') || 'cycle';
      const text = (this.getAttribute('text') || '').toUpperCase();
      const now = new Date();
      let show = mode;
      if (mode === 'cycle') show = Math.floor(now.getTime() / 7000) % 2 === 0 ? 'clock' : 'text';

      let cols, off, bar = -1;
      if (show === 'clock') {
        const hh = String(now.getHours()).padStart(2, '0');
        const mm = String(now.getMinutes()).padStart(2, '0');
        cols = columns(hh + (now.getSeconds() % 2 === 0 ? ':' : ';') + mm);
        off = Math.floor((W - cols.length) / 2);
        bar = Math.floor(now.getSeconds() / 60 * W);
        this.setAttribute('aria-label', `LED panel showing the time, ${hh}:${mm}`);
      } else {
        cols = columns(text);
        // Too wide to fit: scroll it, unless the visitor prefers reduced motion.
        if (cols.length <= W || reduceMotion.matches) off = Math.max(0, Math.floor((W - cols.length) / 2));
        else off = W - (this.tick % (cols.length + W));
        this.setAttribute('aria-label', `LED panel showing: ${text}`);
      }

      for (let y = 0; y < H; y++) {
        for (let x = 0; x < W; x++) {
          const gy = y - 2, cx = x - off;
          let cls = 'led-px';
          if (gy >= 0 && gy < 7 && cx >= 0 && cx < cols.length && (cols[cx] >> gy) & 1) cls = 'led-px on';
          else if (y === H - 1 && x <= bar) cls = 'led-px dim';
          const d = this.dots[y * W + x];
          if (d.className !== cls) d.className = cls;
        }
      }
    }
  }

  customElements.define('led-panel', LedPanel);
})();
