// <led-panel mode="cycle|clock|text" text="HELLO"></led-panel>
// A 53 × 11 dot-matrix preview of the Galactic Unicorn.
// The afterglow is pure CSS (see .led-px in site.css): dots switch on fast and fade out slowly.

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
        this.appendChild(grid);
        this.setAttribute('role', 'img');
      }
      this.tick = 0;
      this.draw();
      this.timer = setInterval(() => { this.tick++; this.draw(); }, 110);
    }

    disconnectedCallback() { clearInterval(this.timer); }

    attributeChangedCallback() { if (this.dots) this.draw(); }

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
