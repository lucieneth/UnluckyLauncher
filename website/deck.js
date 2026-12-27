// The Steam Deck on the page: Valve's press picture with our launcher on its screen.
// Buttons are pieces of the same picture laid over it, so they can move when pressed.
{
  const root = document.querySelector('.deck');
  const body = root.querySelector('.deck-body');
  const canvas = root.querySelector('canvas');
  const say = root.querySelector('[aria-live]');
  const g = canvas.getContext('2d');
  const still = matchMedia('(prefers-reduced-motion: reduce)');
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

  // ---- The launcher on the screen ----
  const W = 1280, H = 800, SIDE = 241;
  // Places are [x, y, width, height] in the screenshots: the sidebar row, then what the cursor can stop at in the page
  const PAGES = [
    { name: 'Java', file: 'java', row: [15, 111, 210, 50], spots: [[271, 228, 220, 60], [516, 228, 274, 60], [271, 367, 231, 181], [514, 367, 231, 181], [775, 367, 476, 70], [271, 560, 231, 181], [514, 560, 231, 181]] },
    { name: 'Modded', file: 'modded', row: [15, 165, 210, 50], spots: [[406, 10, 186, 38], [270, 87, 318, 310], [602, 87, 317, 310], [933, 87, 318, 310]] },
    { name: 'Gameplay', file: 'gameplay', row: [15, 251, 210, 50], spots: cards() },
    { name: 'Visuals', file: 'visuals', row: [15, 305, 210, 50], spots: cards() },
    { name: 'Servers', file: 'servers', row: [15, 391, 210, 50], spots: [[808, 111, 152, 44], [971, 111, 152, 44], [277, 224, 122, 34], [270, 324, 640, 40], [270, 653, 898, 40]] },
    { name: 'Syncing', file: 'syncing', row: [15, 445, 210, 50], spots: [[784, 78, 205, 40], [1104, 190, 130, 40], [281, 434, 468, 180], [770, 434, 468, 180]] },
    { name: 'Wardrobe', file: 'wardrobe', row: [15, 503, 210, 213], spots: [[688, 128, 100, 106], [577, 128, 100, 106], [797, 128, 100, 106], [943, 288, 144, 144], [1102, 288, 144, 144], [281, 670, 256, 41]] },
    { name: 'Settings', file: 'settings', spots: [[1120, 209, 102, 42], [1183, 299, 42, 26], [1183, 394, 42, 26], [1002, 475, 222, 40], [1025, 634, 198, 44]] },
  ];
  const SETTINGS = PAGES.length - 1;
  // Settings open over the page: the panel, the gear and the bar at the bottom
  const PANEL = [[488, 56, 782, 680], [1185, 8, 40, 40], [241, 752, 1039, 48]];
  function cards() { return [157, 305, 452, 598].flatMap(y => [[260, y, 484, 131], [760, y, 484, 131]]); }

  let page = 0, cursor = 0, spot = -1, before = 0, old = 0, turned = -1e9, flash = -1e9, ring = [...PAGES[0].row];

  const load = p => p.img || (p.img = Object.assign(new Image(), { src: `assets/deck/${p.file}.jpg`, onload: wake }));
  const ready = i => load(PAGES[i]).complete && PAGES[i].img.naturalWidth > 0;
  const target = () => spot >= 0 ? PAGES[page].spots[spot] : PAGES[cursor].row;

  function open(next) {
    if (next === page) return;
    old = page; page = next; turned = performance.now();
    if (next === SETTINGS) { before = old; spot = 0; } else { cursor = next; spot = -1; }
    if (taken) say.textContent = PAGES[next].name;
  }
  /** The nearest spot in a direction, or -1. */
  function nearest(way) {
    const [x, y, w, h] = target(), cx = x + w / 2, cy = y + h / 2, flat = way === 'left' || way === 'right', sign = way === 'right' || way === 'down' ? 1 : -1;
    let best = -1, least = Infinity;
    PAGES[page].spots.forEach(([a, b, c, d], i) => {
      const dx = a + c / 2 - cx, dy = b + d / 2 - cy, ahead = (flat ? dx : dy) * sign;
      // Next to it, not only a little further along
      if (i === spot || ahead < 12 || (flat ? b >= y + h || b + d <= y : false)) return;
      const far = ahead + Math.abs(flat ? dy : dx) * 0.6;
      if (far < least) { least = far; best = i; }
    });
    return best;
  }
  function act(what) {
    const inside = spot >= 0;
    if (what === 'up' || what === 'down' || what === 'left' || what === 'right') {
      if (inside) {
        const next = nearest(what);
        if (next >= 0) spot = next;
        else if (what === 'left' && page !== SETTINGS) { spot = -1; cursor = page; }
      } else if (what === 'right') { if (cursor === page) spot = 0; }
      else if (what !== 'left') cursor = clamp(cursor + (what === 'up' ? -1 : 1), 0, SETTINGS - 1);
    }
    if (what === 'a') {
      if (inside) flash = performance.now();
      else if (cursor === page) spot = 0; else open(cursor);
    }
    if (what === 'b') { if (page === SETTINGS) open(before); else { spot = -1; cursor = page; } }
    if (what === 'x' && page === 0) { spot = 0; flash = performance.now(); }
    if (what === 'l1' || what === 'r1') open(((page === SETTINGS ? before : page) + (what === 'l1' ? -1 : 1) + SETTINGS) % SETTINGS);
    if (what === 'menu') open(page === SETTINGS ? before : SETTINGS);
    wake();
  }

  const part = (img, [x, y, w, h], down = 0) => g.drawImage(img, x, y, w, h, x, y + down, w, h);
  /** Draws a page as it stands: its sidebar at once, the rest faded in from a little below. */
  function drawPage(i, ease) {
    const { img } = PAGES[i], down = (1 - ease) * 16;
    if (i === SETTINGS) {
      if (ready(before)) g.drawImage(PAGES[before].img, 0, 0);
      g.globalAlpha = ease;
      part(img, PANEL[0], down); part(img, PANEL[1]); part(img, PANEL[2]);
    } else {
      g.save(); g.beginPath(); g.rect(SIDE, 0, W - SIDE, H); g.clip();
      g.globalAlpha = ease; g.drawImage(img, 0, down);
      g.restore();
      g.globalAlpha = 1; part(img, [0, 0, SIDE, H]);
    }
    g.globalAlpha = 1;
  }

  // ---- Drawing, only while something moves ----
  let raf = 0, last = 0, visible = false, lean = [0, 0], leanTo = [0, 0];
  function wake() { if (visible && !raf) { last = 0; raf = requestAnimationFrame(frame); } }
  function frame(now) {
    const dt = last ? Math.min(now - last, 60) : 7; last = now;
    const near = ms => still.matches ? 1 : 1 - Math.exp(-dt / ms);
    const t = still.matches ? 1 : clamp((now - turned) / 260, 0, 1), ease = 1 - (1 - t) ** 3;
    let moving = t < 1;

    g.setTransform(canvas.width / W, 0, 0, canvas.height / H, 0, 0);
    g.imageSmoothingQuality = 'high';
    if (ready(page)) {
      if (t < 1 && ready(old)) drawPage(old, 1);
      drawPage(page, ease);
      const to = target(), k = near(45);
      ring = ring.map((v, i) => Math.abs(to[i] - v) < 0.3 ? to[i] : v + (to[i] - v) * k);
      moving ||= ring.some((v, i) => v !== to[i]);
      const lit = 1 - clamp((now - flash) / 320, 0, 1);
      moving ||= lit > 0;
      g.beginPath(); g.roundRect(ring[0] - 2, ring[1] - 2, ring[2] + 4, ring[3] + 4, 11);
      if (lit) { g.fillStyle = `rgb(221 214 254 / ${lit * 0.45})`; g.fill(); }
      g.strokeStyle = '#ddd6fe'; g.lineWidth = 4; g.stroke();
    }

    lean = lean.map((v, i) => Math.abs(leanTo[i] - v) < 0.01 ? leanTo[i] : v + (leanTo[i] - v) * near(110));
    moving ||= lean.some((v, i) => v !== leanTo[i]);
    body.style.transform = lean[0] || lean[1] ? `rotateX(${lean[1]}deg) rotateY(${lean[0]}deg)` : '';

    const pad = readPad();
    raf = visible && (moving || pad) ? requestAnimationFrame(frame) : 0;
  }
  new ResizeObserver(() => {
    const w = Math.min(W, Math.round(canvas.clientWidth * devicePixelRatio));
    if (!w) return;
    canvas.width = w; canvas.height = Math.round(w * H / W);
    wake();
  }).observe(canvas);
  new IntersectionObserver(e => {
    visible = e.at(-1).isIntersecting;
    if (visible) { PAGES.forEach(load); wake(); show(); } else clearTimeout(tour);
  }).observe(root);

  // ---- Buttons ----
  const PIC = { w: 2000, h: 760 };
  // Middle and size in the picture, then how round and what kind
  const PARTS = {
    dpad: [189, 138, 148, 148, '30px', 'cross'],
    lstick: [364, 168, 112, 112, '50%', 'stick'], rstick: [1636, 168, 112, 112, '50%', 'stick'],
    y: [1811, 83, 58, 58, '50%'], x: [1757, 137, 58, 58, '50%'], b: [1865, 137, 58, 58, '50%'], a: [1811, 191, 58, 58, '50%'],
    view: [291, 62, 60, 28, '14px'], menu: [1709, 62, 60, 28, '14px'],
    steam: [398, 530, 106, 44, '22px'], quick: [1601, 530, 106, 44, '22px'],
    lpad: [348, 373, 196, 196, '26px', 'pad'], rpad: [1652, 373, 196, 196, '26px', 'pad'],
    l1: [255, 26, 250, 30, '0', 'edge'], r1: [1745, 26, 250, 30, '0', 'edge'],
  };
  const P = {}, ARROW = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
  for (const [name, [x, y, w, h, round, kind = 'round']] of Object.entries(PARTS)) {
    const el = P[name] = document.createElement('i');
    el.className = `part ${kind}`;
    Object.assign(el.style, {
      left: `${(x - w / 2) / PIC.w * 100}%`, top: `${(y - h / 2) / PIC.h * 100}%`, width: `${w / PIC.w * 100}%`, height: `${h / PIC.h * 100}%`,
      borderRadius: round.endsWith('px') ? `${parseFloat(round) / w * 100}% / ${parseFloat(round) / h * 100}%` : round,
      backgroundSize: `${PIC.w / w * 100}% ${PIC.h / h * 100}%`,
      backgroundPosition: `${(x - w / 2) / (PIC.w - w) * 100}% ${(y - h / 2) / (PIC.h - h) * 100}%`,
    });
    el.addEventListener('pointerdown', e => {
      if (e.button) return;
      e.preventDefault(); take(); canvas.focus({ preventScroll: true, focusVisible: false });
      const dx = e.offsetX - el.offsetWidth / 2, dy = e.offsetY - el.offsetHeight / 2;
      const way = Math.abs(dx) > Math.abs(dy) ? (dx > 0 ? 'right' : 'left') : dy > 0 ? 'down' : 'up';
      held = el; press(kind === 'cross' || kind === 'stick' ? way : name, el);
    });
    body.append(el);
  }
  const partOf = what => ARROW[what] ? P.dpad : P[what];
  const push = (el, x, y) => { el.style.setProperty('--x', x); el.style.setProperty('--y', y); };
  let held = null;
  function press(what, el = partOf(what)) {
    if (ARROW[what]) push(el, ...ARROW[what]);
    el.classList.add('down'); act(what);
  }
  const release = el => { if (el) { el.classList.remove('down'); push(el, 0, 0); } };
  const tap = what => { press(what); setTimeout(release, 130, partOf(what)); };
  for (const end of ['pointerup', 'pointercancel']) addEventListener(end, () => { release(held); held = null; });

  // Shows itself off until somebody takes over
  const TOUR = ['down', 'a', 'right', 'down', 'right', 'b', 'down', 'a', 'right', 'right', 'down', 'r1', 'r1', 'r1', 'menu', 'down', 'b', 'r1', 'r1'];
  let tour = 0, step = 0, taken = false;
  function show() {
    clearTimeout(tour);
    if (taken || still.matches) return;
    tour = setTimeout(() => { tap(TOUR[step++ % TOUR.length]); show(); }, 1300);
  }
  const take = () => { taken = true; clearTimeout(tour); };

  // The screen can be clicked too
  const under = e => {
    const x = e.offsetX / canvas.clientWidth * W, y = e.offsetY / canvas.clientHeight * H;
    const on = r => r && x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3];
    if (on(PANEL[1])) return { gear: true };
    const s = PAGES[page].spots.findIndex(on);
    if (s >= 0) return { spot: s };
    const row = PAGES.findIndex(p => on(p.row));
    return row >= 0 ? { row } : null;
  };
  canvas.addEventListener('pointerdown', e => {
    if (e.button) return;
    take();
    const at = under(e);
    if (at?.gear) act('menu');
    else if (at?.row >= 0) { spot = -1; cursor = at.row; open(at.row); }
    else if (at) { spot = at.spot; flash = performance.now(); }
    wake();
  });
  canvas.addEventListener('pointermove', e => { canvas.style.cursor = under(e) ? 'pointer' : 'default'; });

  // Leans towards the mouse like the other windows
  root.addEventListener('pointermove', e => {
    if (e.pointerType !== 'mouse' || still.matches) return;
    const r = root.getBoundingClientRect();
    leanTo = [clamp((e.clientX - r.left) / r.width * 2 - 1, -1, 1) * 5, -clamp((e.clientY - r.top) / r.height * 2 - 1, -1, 1) * 5];
    wake();
  });
  root.addEventListener('pointerleave', () => { leanTo = [0, 0]; wake(); });

  const KEYS = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'a', ' ': 'a', Escape: 'b', Backspace: 'b', x: 'x', q: 'l1', e: 'r1', m: 'menu' };
  canvas.addEventListener('keydown', e => { const what = KEYS[e.key]; if (what && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); take(); press(what); } });
  canvas.addEventListener('keyup', e => release(KEYS[e.key] && partOf(KEYS[e.key])));
  canvas.addEventListener('blur', () => Object.values(P).forEach(el => { if (el !== held) release(el); }));
  root.parentElement.querySelectorAll('[data-press]').forEach(b => b.addEventListener('click', () => { take(); tap(b.dataset.press); }));

  // A real controller works too
  const PAD = { 0: 'a', 1: 'b', 2: 'x', 3: 'y', 4: 'l1', 5: 'r1', 8: 'view', 9: 'menu', 12: 'up', 13: 'down', 14: 'left', 15: 'right' };
  let pressed = {}, pushed = '';
  function readPad() {
    const pad = navigator.getGamepads?.().find(p => p?.connected && p.mapping === 'standard');
    if (!pad) return false;
    for (const [i, what] of Object.entries(PAD)) {
      const on = !!pad.buttons[i]?.pressed;
      if (on !== !!pressed[i]) { pressed[i] = on; if (on) { take(); press(what); } else release(partOf(what)); }
    }
    const [x, y, rx, ry] = pad.axes, quiet = v => Math.abs(v) < 0.12 ? 0 : v;
    const way = Math.hypot(x, y) > 0.55 ? Math.abs(x) > Math.abs(y) ? (x > 0 ? 'right' : 'left') : y > 0 ? 'down' : 'up' : '';
    if (way !== pushed) { pushed = way; if (way) { take(); act(way); } }
    if (!held) { push(P.lstick, quiet(x), quiet(y)); push(P.rstick, quiet(rx), quiet(ry)); }
    return true;
  }
  addEventListener('gamepadconnected', wake);
}
