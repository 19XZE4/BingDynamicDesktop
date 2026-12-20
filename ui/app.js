// Bing Dynamic Desktop window: the overview and the Settings page, ported from the final
// mockup. The Rust side (src/window.rs) supplies the data through `invoke`.
import { html, render, useState, useEffect, useRef } from './vendor/preact-htm.js';

const TAURI = window.__TAURI__;
const invoke = TAURI ? TAURI.core.invoke : window.__BDD_MOCK__.invoke;
// Pictures come through the app's img:// protocol. Quotes and brackets in a path are
// percent-encoded too, so a folder like C:\Users\O'Brien can't break a CSS url('...').
const imgUrl = (path, small, v) => {
  if (!path) return '';
  const base = (TAURI ? TAURI.core.convertFileSrc(path, 'img') : window.__BDD_MOCK__.url(path))
    .replace(/['()]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  const q = [small ? 'w=480' : '', v ? `v=${v}` : ''].filter(Boolean).join('&');
  return q ? `${base}?${q}` : base;
};
const win = () => (TAURI ? TAURI.window.getCurrentWindow() : null);

// ---------------------------------------------------------------------------------------------
// Times of day (same order as src/phases.rs)
// ---------------------------------------------------------------------------------------------
const PH = [
  { key: 'midnight', label: 'Midnight', sky: 'linear-gradient(#050a1c,#0d1836 60%,#16224a)', sw: '#16224a' },
  { key: 'morning_twilight', label: 'Morning twilight', sky: 'linear-gradient(#101b45,#3b3f78 55%,#c98a7a)', sw: '#3b3f78' },
  { key: 'sunrise', label: 'Sunrise', sky: 'linear-gradient(#3d5a9e,#e59a8c 55%,#ffcf8a)', sw: '#e59a8c' },
  { key: 'early_morning', label: 'Early morning', sky: 'linear-gradient(#7fb0e8,#cfe2f0 60%,#f7e3c0)', sw: '#a9cbe9' },
  { key: 'late_morning', label: 'Late morning', sky: 'linear-gradient(#4f93e0,#a8d0f2 65%,#e2f0f7)', sw: '#6fa8e6' },
  { key: 'noon', label: 'Noon', sky: 'linear-gradient(#2f7fe0,#8cc4f5 65%,#d9eefa)', sw: '#4a92e6' },
  { key: 'afternoon', label: 'Afternoon', sky: 'linear-gradient(#3a85dc,#9cc8ef 65%,#e8eedf)', sw: '#5f9be0' },
  { key: 'late_afternoon', label: 'Late afternoon', sky: 'linear-gradient(#5c8fd0,#e8c28e 70%,#f5d79c)', sw: '#e0b57e' },
  { key: 'sunset', label: 'Sunset', sky: 'linear-gradient(#2c3a78,#d4606a 50%,#ffb062)', sw: '#e0745e' },
  { key: 'evening_twilight', label: 'Evening twilight', sky: 'linear-gradient(#141c4a,#4a3a7a 55%,#c06a8a)', sw: '#5a3f80' },
  { key: 'night', label: 'Night', sky: 'linear-gradient(#060b22,#121c42 60%,#1f2a58)', sw: '#1b2650' },
];
const BOUND_PHASE = (k) => (k + 1) % 11; // b[k] is where time of day k+1 starts

const circ = (cx, cy, r) => `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`;
const rays = (cx, cy, r, n, len, from = 0, to = 360) => {
  let d = '';
  for (let k = 0; k < n; k++) {
    const a = ((from + ((to - from) * k) / (n - (to - from === 360 ? 0 : 1))) * Math.PI) / 180;
    d += `M${(cx + Math.cos(a) * (r + 1.5)).toFixed(1)} ${(cy + Math.sin(a) * (r + 1.5)).toFixed(1)}L${(cx + Math.cos(a) * (r + 1.5 + len)).toFixed(1)} ${(cy + Math.sin(a) * (r + 1.5 + len)).toFixed(1)}`;
  }
  return d;
};
const MOON = 'M15 3.5a7 7 0 1 0 5.5 11.3A6 6 0 0 1 15 3.5z';
const star = (x, y) => `M${x} ${y - 1.5}v3M${x - 1.5} ${y}h3`;
const HZ = 'M2 19h20';
const ICON = {
  midnight: MOON + star(5, 5) + star(8, 10),
  morning_twilight: HZ + 'M7 19a5 5 0 0 1 10 0' + star(6, 6) + star(17, 8),
  sunrise: HZ + 'M7 19a5 5 0 0 1 10 0' + rays(12, 19, 5, 5, 2.5, 200, 340) + 'M12 3v4M10 5l2-2 2 2',
  early_morning: HZ + circ(8, 13, 3) + rays(8, 13, 3, 6, 2),
  late_morning: circ(10, 10, 3.5) + rays(10, 10, 3.5, 8, 2.5),
  noon: circ(12, 11, 4) + rays(12, 11, 4, 8, 3),
  afternoon: circ(14, 10, 3.5) + rays(14, 10, 3.5, 8, 2.5),
  late_afternoon: HZ + circ(16, 13, 3) + rays(16, 13, 3, 6, 2),
  sunset: HZ + 'M7 19a5 5 0 0 1 10 0' + rays(12, 19, 5, 5, 2.5, 200, 340) + 'M12 3v4M10 5l2 2 2-2',
  evening_twilight: HZ + 'M7 19a5 5 0 0 1 10 0' + 'M17 3.5a4 4 0 1 0 3 6.6A3.4 3.4 0 0 1 17 3.5z',
  night: MOON + star(5, 7),
};

// Accent colours that follow the time of day (light grey by day, orange at sunrise/sunset, navy at night)
const ACC = {
  day: { acc: '#e4e7ee', text: '#1a1e27', ring: '#f4f6fa', soft: 'rgba(228,231,238,0.22)', glow: 'rgba(255,255,255,0.75)' },
  sun: { acc: '#f08a3e', text: '#1f1206', ring: '#ffb27a', soft: 'rgba(240,138,62,0.24)', glow: 'rgba(255,170,100,0.8)' },
  dusk: { acc: '#4b5fa8', text: '#ffffff', ring: '#aab8ff', soft: 'rgba(75,95,168,0.35)', glow: 'rgba(150,170,255,0.7)' },
  night: { acc: '#22356f', text: '#ffffff', ring: '#9fb2ff', soft: 'rgba(34,53,111,0.45)', glow: 'rgba(130,155,255,0.7)' },
};
const ACC_OF = { midnight: 'night', night: 'night', morning_twilight: 'dusk', evening_twilight: 'dusk', sunrise: 'sun', sunset: 'sun' };
const accOf = (key) => ACC[ACC_OF[key] || 'day'];
const LIGHT = ['early_morning', 'late_morning', 'noon', 'afternoon', 'late_afternoon'];
const skyStops = (p) => p.sky.match(/#[0-9a-f]{6}/gi);

// ---------------------------------------------------------------------------------------------
// Time helpers and the timeline model (11 boundaries in local minutes, b[10] = midnight starts)
// ---------------------------------------------------------------------------------------------
const hhmm = (m) => { const t = ((Math.round(m) % 1440) + 1440) % 1440; return `${String(Math.floor(t / 60)).padStart(2, '0')}:${String(t % 60).padStart(2, '0')}`; };
const to12 = (s) => (typeof s === 'string' ? s.replace(/\b(\d{2}):(\d{2})\b/g, (_, h, m) => { const H = Number(h) % 24; return `${H % 12 === 0 ? 12 : H % 12}:${m} ${H < 12 ? 'AM' : 'PM'}`; }) : s);
const parseTime = (s) => {
  const t = (s || '').trim().toUpperCase();
  const m = /^(\d{1,2})(?::?(\d{2}))?\s*(AM|PM|A|P)?$/.exec(t);
  if (!m) return null;
  let h = Number(m[1]); const mm = Number(m[2] || 0);
  if (m[3]) { if (h < 1 || h > 12) return null; h = (h % 12) + (m[3][0] === 'P' ? 12 : 0); }
  if (h > 23 || mm > 59) return null;
  return h * 60 + mm;
};
// Close up the removed times of day, by the same rules as collapse_removed in src/solar.rs (keep
// the two in step): a run of removed neighbours closes up as one, at its middle; a run that
// includes midnight closes up at the ends of the day; if every time is removed, nothing changes.
function collapseAll(b, removed) {
  const gone = PH.map((_, j) => removed.includes(j));
  if (gone.every(Boolean) || !gone.some(Boolean)) return b;
  if (gone[0]) {
    b[0] = 0; b[10] = 1440;
    for (let j = 1; j <= 10 && gone[j]; j++) b[j] = 0;
    for (let j = 10; j >= 1 && gone[j]; j--) b[j - 1] = 1440;
  }
  for (let s = 1; s <= 10; s++) {
    if (!gone[s]) continue;
    let e = s;
    while (e < 10 && gone[e + 1]) e++;
    if (!(gone[0] && (s === 1 || e === 10))) {
      const mid = Math.floor((b[s - 1] + b[e]) / 2); // integer maths, as in Rust
      for (let k = s - 1; k <= e; k++) b[k] = mid;
    }
    s = e;
  }
  return b;
}
const widthOf = (b, j) => (j === 0 ? b[0] + (1440 - b[10]) : b[j] - b[j - 1]);
const centerOf = (b, j) => (j === 0 ? (b[0] >= 1440 - b[10] ? b[0] / 2 : (b[10] + 1440) / 2) : (b[j - 1] + b[j]) / 2);
const startsOf = (b) => [0, ...b.slice(0, 10)];
const endsOf = (b) => [b[0], ...b.slice(1, 10), b[10]];
function phaseAt(b, m) {
  const t = ((m % 1440) + 1440) % 1440;
  if (t >= b[10] || t < b[0]) return 0;
  const s = startsOf(b), e = endsOf(b);
  for (let j = 1; j < 11; j++) if (s[j] <= t && t < e[j]) return j;
  return 0;
}
const sameB = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const ymd = (d) => `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
const dateOf = (s) => (s && s.length === 8 ? new Date(Number(s.slice(0, 4)), Number(s.slice(4, 6)) - 1, Number(s.slice(6, 8))) : null);
function dayNames(dateStr) {
  const d = dateOf(dateStr);
  if (!d) return { name: '', date: '' };
  const today = new Date();
  const yest = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
  const short = `${WEEKDAYS[d.getDay()].slice(0, 3)}, ${MONTHS[d.getMonth()].slice(0, 3)} ${d.getDate()}`;
  const name = ymd(d) === ymd(today) ? 'Today' : ymd(d) === ymd(yest) ? 'Yesterday' : WEEKDAYS[d.getDay()].slice(0, 3);
  return { name, date: short };
}

// Seconds per picture for each model (rough, for the "what tonight looks like" bar)
const TIER_INFO = {
  basic: { name: 'Colour grading', sub: 'No AI', vramText: 'Any PC', qText: 'Basic', secs: 2 },
  light: { name: 'FLUX Kontext Light', sub: '3-bit', vramText: '6 GB VRAM', qText: 'Good', secs: 100, vram: 6 },
  balanced: { name: 'FLUX Kontext Balanced', sub: '4-bit', vramText: '8 GB VRAM', qText: 'Very good', secs: 200, vram: 8 },
  quality: { name: 'FLUX Kontext Max', sub: '8-bit', vramText: '16 GB VRAM', qText: 'Best', secs: 340, vram: 16 },
};
const SOURCES = [
  { id: 'bing', name: 'Bing image of the day', sub: 'Landscape photos, new around midnight. The default.' },
  { id: 'wikipedia', name: 'Wikipedia picture of the day', sub: "Featured pictures. Ones that aren't landscape get cropped to fit." },
  { id: 'apod', name: 'NASA Astronomy Picture of the Day', sub: 'Space photos. Days with a video instead of a picture are skipped.' },
  { id: 'custom', name: 'My own source', sub: 'A web address that gives a new picture each day, or a folder of pictures.' },
];
const FITS = [['fill', 'Fill'], ['fit', 'Fit'], ['stretch', 'Stretch'], ['centre', 'Centre'], ['span', 'Span across monitors']];
const COUNTRIES = [['US', 'United States'], ['CA', 'Canada'], ['GB', 'United Kingdom'], ['IE', 'Ireland'], ['AU', 'Australia'], ['NZ', 'New Zealand'], ['DE', 'Germany'], ['AT', 'Austria'], ['CH', 'Switzerland'], ['FR', 'France'], ['BE', 'Belgium'], ['NL', 'Netherlands'], ['ES', 'Spain'], ['PT', 'Portugal'], ['IT', 'Italy'], ['DK', 'Denmark'], ['SE', 'Sweden'], ['NO', 'Norway'], ['FI', 'Finland'], ['PL', 'Poland'], ['CZ', 'Czechia'], ['JP', 'Japan'], ['IN', 'India'], ['BR', 'Brazil'], ['MX', 'Mexico'], ['ZA', 'South Africa']];

// ---------------------------------------------------------------------------------------------
// Small shared bits
// ---------------------------------------------------------------------------------------------
const Icon = ({ d, size = 18, sw = 1.8, style = '' }) => html`<svg width=${size} height=${size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width=${sw} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style=${style}><path d=${d}></path></svg>`;

// A settings change still waiting to be saved; the close button saves it first.
const pendingSave = { flush: () => Promise.resolve() };

function WindowButtons({ fg }) {
  const w = win();
  const close = async () => {
    // Commit a half-typed field (its blur handler saves it), then save before closing.
    const el = document.activeElement;
    if (el && el !== document.body && el.blur) el.blur();
    try { await Promise.race([pendingSave.flush(), new Promise((r) => setTimeout(r, 1500))]); } catch (e) { console.error(e); }
    if (w) w.close();
  };
  return html`<div role="group" aria-label="Window" style="position: absolute; z-index: 30; top: 0; right: 0; display: flex; color: ${fg}">
    <button class="wc" aria-label="Minimize" title="Minimize" onClick=${() => w && w.minimize()} style="color: ${fg}"><svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5h10" stroke="currentColor" stroke-width="1"></path></svg></button>
    <button class="wc" aria-label="Maximize" title="Maximize" onClick=${() => w && w.toggleMaximize()} style="color: ${fg}"><svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true"><rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" stroke-width="1" rx="1"></rect></svg></button>
    <button class="wc x" aria-label="Close" title="Close" onClick=${close} style="color: ${fg}"><svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 0l10 10M10 0L0 10" stroke="currentColor" stroke-width="1"></path></svg></button>
  </div>`;
}
// Empty top strip you can drag the window by (double-click maximises).
const DragStrip = ({ h = 30 }) => html`<div data-tauri-drag-region style="position: absolute; z-index: 6; left: 0; right: 140px; top: 0; height: ${h}px"></div>`;

// ---------------------------------------------------------------------------------------------
// The app
// ---------------------------------------------------------------------------------------------
function App() {
  const [snap, setSnap] = useState(null);
  const [cfg, setCfgState] = useState(null);
  const [page, setPage] = useState('overview');
  const dirty = useRef(0);
  const saveTimer = useRef(null);
  const saving = useRef(Promise.resolve());
  const seq = useRef(0);
  const lastKey = useRef('');
  const cfgRef = useRef(null);
  cfgRef.current = cfg;

  // Fresh data about once a second. The next request waits for the last answer, and an answer
  // that comes back after a newer request was sent is dropped.
  const poll = async () => {
    const mine = ++seq.current;
    try {
      const s = await invoke('snapshot');
      if (mine !== seq.current) return;
      // The clock moves under a pixel a second, so only redraw when something else changed or
      // a few seconds have passed (the glass bar is costly to repaint).
      s.now_min = Math.floor(s.now_min * 4) / 4;
      const key = JSON.stringify(s);
      if (key === lastKey.current && dirty.current === 0) return;
      lastKey.current = key;
      setSnap(s);
      if (!dirty.current) setCfgState(s.cfg);
    } catch (e) { console.error(e); }
  };
  useEffect(() => {
    let alive = true;
    let timer = null;
    const loop = async () => { await poll(); if (alive) timer = setTimeout(loop, 1000); };
    loop();
    return () => { alive = false; clearTimeout(timer); };
  }, []);

  // Change settings: shown at once, saved a moment later (the background app picks them up).
  const saveNow = () => {
    clearTimeout(saveTimer.current);
    saveTimer.current = null;
    const mine = dirty.current;
    saving.current = Promise.resolve(invoke('save_config', { cfg: cfgRef.current }))
      .catch((e) => console.error(e))
      .then(() => { if (dirty.current === mine) { dirty.current = 0; poll(); } });
    return saving.current;
  };
  const setCfg = (patch) => {
    const next = { ...cfgRef.current, ...(typeof patch === 'function' ? patch(cfgRef.current) : patch) };
    cfgRef.current = next;
    setCfgState(next);
    dirty.current += 1;
    clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(saveNow, 300);
  };
  pendingSave.flush = () => (saveTimer.current ? saveNow() : saving.current);

  // The thin window border is only drawn while the window isn't maximised.
  const [maxed, setMaxed] = useState(false);
  useEffect(() => {
    const w = win();
    if (!w) return undefined;
    const check = () => w.isMaximized().then(setMaxed).catch(() => {});
    check();
    window.addEventListener('resize', check);
    return () => window.removeEventListener('resize', check);
  }, []);

  if (!snap || !cfg) return html`<div style="position:absolute;inset:0;background:#0b0d12"></div>`;
  const ctx = { snap, cfg, setCfg, setPage, poll };
  return html`
    ${page === 'overview' ? html`<${Overview} ...${ctx} />` : html`<${Settings} ...${ctx} />`}
    ${maxed ? null : html`<div class="frame"></div>`}`;
}

// ---------------------------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------------------------
// Quick model switcher (edit mode): the installed models, each with its own remake button and,
// while it's being made, a progress bar. Everything else about models is in Settings.
function ModelPicker({ snap, cfg, setCfg, glass, setPage }) {
  const [open, setOpen] = useState(false);
  const box = useRef(null);
  useEffect(() => {
    if (!open) return undefined;
    const f = (e) => { if (box.current && !box.current.contains(e.target)) setOpen(false); };
    const k = (e) => { if (e.key === 'Escape') { e.stopPropagation(); setOpen(false); } };
    document.addEventListener('mousedown', f);
    window.addEventListener('keydown', k, true);
    return () => { document.removeEventListener('mousedown', f); window.removeEventListener('keydown', k, true); };
  }, [open]);
  const S = snap.status;
  const nameOf = (k) => (TIER_INFO[k] || {}).name || k;
  const shown = snap.shown_tier;
  const installed = snap.tiers.filter((t) => t.installed);
  const pill = 'display: flex; align-items: center; gap: 6px; padding: 6px 12px; min-height: 32px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.35); color: #ffffff; font: 500 12px Inter, sans-serif; cursor: pointer';
  return html`<div ref=${box} style="position: relative">
    <button class="pill" aria-haspopup="listbox" aria-expanded=${open} onClick=${() => setOpen(!open)} title="Switch the AI model" style="${pill}; ${glass}">
      <${Icon} d="M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3zM12 12l8-4.5M12 12v9M12 12L4 7.5" size="13" sw="2" />${nameOf(shown)}
      <${Icon} d=${open ? 'M6 15l6-6 6 6' : 'M6 9l6 6 6-6'} size="12" sw="2.4" />
    </button>
    ${open ? html`<div role="listbox" aria-label="AI model" style="position: absolute; z-index: 9; right: 0; bottom: calc(100% + 8px); width: 270px; padding: 4px; border-radius: 10px; background: rgba(16,19,28,0.96); backdrop-filter: blur(18px) saturate(1.2); border: 1px solid rgba(255,255,255,0.22); box-shadow: 0 14px 36px rgba(0,0,0,0.5)">
      ${installed.map((t) => {
        const on = t.key === shown;
        const busy = S.busy && S.making_tier === t.key;
        return html`<div key=${t.key} role="option" aria-selected=${on} onClick=${() => { setCfg({ model_tier: t.key }); setOpen(false); }} style="display: flex; flex-direction: column; gap: 3px; padding: 3px 6px 3px 8px; border-radius: 6px; cursor: pointer; ${on ? 'background: rgba(255,255,255,0.14)' : ''}">
          <div style="display: flex; align-items: center; gap: 8px">
            <span style="width: 14px; display: inline-flex; color: #ffffff">${on ? html`<${Icon} d="M5 12l5 5 9-10" size="13" sw="3" />` : null}</span>
            <span style="flex: 1; font: 600 12px Inter, sans-serif; color: #ffffff">${nameOf(t.key)} <span style="font-weight: 400; color: #c3cadb">${(TIER_INFO[t.key] || {}).sub || ''}</span></span>
            <button aria-label=${`Remake today's set with ${nameOf(t.key)}`} title=${`Remake today's set with ${nameOf(t.key)} (other models' pictures stay)`} disabled=${busy} onClick=${(e) => { e.stopPropagation(); invoke('command', { cmd: `regenerate-tier ${t.key}` }); }} style="width: 22px; height: 22px; display: inline-flex; align-items: center; justify-content: center; border-radius: 50%; border: 1px solid rgba(255,255,255,0.35); background: rgba(255,255,255,0.08); color: #ffffff; cursor: ${busy ? 'default' : 'pointer'}; opacity: ${busy ? 0.5 : 1}"><${Icon} d="M21 12a9 9 0 1 1-3-6.7L21 8M21 3v5h-5" size="11" sw="2.4" /></button>
          </div>
          ${busy ? html`<div style="margin: 0 0 2px 22px; display: flex; align-items: center; gap: 8px"><div style="flex: 1; height: 4px; border-radius: 3px; background: rgba(255,255,255,0.15); overflow: hidden"><div style="height: 100%; border-radius: 3px; background: linear-gradient(90deg, #7fb2ff, #c4dcff); transition: width 0.4s linear; width: ${Math.round(Math.max(0.03, S.progress || 0) * 100)}%"></div></div><span style="font-size: 11px; color: #c3cadb; white-space: nowrap">${Math.round((S.progress || 0) * 100)}%</span></div>` : null}
        </div>`;
      })}
      <button onClick=${() => { setOpen(false); setPage('settings'); }} style="width: 100%; margin-top: 2px; padding: 5px 8px; border: 0; border-top: 1px solid rgba(255,255,255,0.12); background: transparent; color: #b9c8ff; font: 500 12px Inter, sans-serif; text-align: left; cursor: pointer">All models and downloads in Settings…</button>
    </div>` : null}
  </div>`;
}

function Overview({ snap, cfg, setCfg, setPage }) {
  const [st, setSt] = useState(() => {
    const held = snap.status.held;
    if (!held) return {};
    for (let d = 0; d < snap.days.length; d++) {
      const j = snap.days[d].images.indexOf(held);
      if (j >= 0) return { dayKey: d > 0 ? snap.days[d].folder : undefined, viewMin: j === phaseAt(snap.bounds, snap.now_min) && d === 0 ? undefined : centerOf(snap.bounds, j) };
    }
    return {};
  });
  const set = (p) => setSt((o) => ({ ...o, ...p }));
  const stRef = useRef(st); stRef.current = st;
  const barRef = useRef(null);
  const sent = useRef(snap.status.held || null);
  const fade = useRef({ layers: [], n: 0 });
  const pill = useRef({ at: null, n: 0 });
  const [, force] = useState(0);
  const [barW, setBarW] = useState(1130);
  useEffect(() => {
    const ro = new ResizeObserver(() => barRef.current && setBarW(barRef.current.getBoundingClientRect().width));
    if (barRef.current) ro.observe(barRef.current);
    return () => ro.disconnect();
  }, []);

  const c12 = !!cfg.clock_12h;
  const T = (s) => (c12 ? to12(s) : s);
  const removed = cfg.removed || [];
  const liveList = PH.map((_, j) => j).filter((j) => !removed.includes(j));
  const canRemove = liveList.length > 1; // one time of day always stays
  const sunRaw = snap.sun_raw;
  const sunB = collapseAll(sunRaw.slice(), removed);
  const b = st.b ?? snap.bounds;
  const editing = !!st.editing;
  const nowM = snap.now_min;
  const starts = startsOf(b), ends = endsOf(b);
  const selMin = st.viewMin ?? nowM;
  const idx = phaseAt(b, selMin);
  const autoIdx = phaseAt(b, nowM);
  const p = PH[idx];
  const a = accOf(p.key);
  const days = snap.days;
  // The picked day is kept by its folder, so it stays picked when a new day arrives.
  const dayI = Math.max(0, st.dayKey ? days.findIndex((d) => d.folder === st.dayKey) : 0);
  const pickDay = (i) => ({ dayKey: i > 0 && days[i] ? days[i].folder : undefined });
  const day = days[dayI];
  const live = st.viewMin == null && dayI === 0;
  const stops = skyStops(p);
  const horizon = stops[stops.length - 1];

  // Save the timeline: keep following the sun when it matches the sun.
  const saveTimes = (nb, rem = removed) => {
    const sb = collapseAll(sunRaw.slice(), rem);
    setCfg({ custom_times: sameB(nb, sb) ? [] : nb.map((x) => Math.round(x)), removed: rem });
  };

  // ---- the picture: the new one fades in over the old one, never through black ----
  const url = day ? imgUrl(day.images[idx], false, day.versions && day.versions[idx]) : '';
  const fl = fade.current;
  if (url && (fl.layers.length === 0 || fl.layers[fl.layers.length - 1].url !== url)) {
    fl.n += 1;
    fl.layers = [...fl.layers.filter((l) => l.loaded), { url, n: fl.n, loaded: false }].slice(-3);
  }

  // ---- keep the desktop in step with what's picked here ----
  useEffect(() => {
    if (st.drag) return;
    const want = live || !day ? null : day.images[idx];
    if (sent.current === want) return;
    sent.current = want;
    invoke('command', { cmd: want ? `hold ${want}` : 'live' });
  });

  // ---- AI progress in the bar ----
  // Only the model being viewed: another model being remade in the background doesn't show here.
  const mineBusy = snap.status.busy && (!snap.status.making_tier || snap.status.making_tier === snap.shown_tier);
  const making = mineBusy ? snap.status.making : '';
  const fillOf = (i) => {
    if (!day) return 0;
    if (dayI > 0 || day.made[i]) return 1;
    if (making === PH[i].key && snap.status.busy) return Math.max(0.04, snap.status.progress || 0);
    return 0;
  };

  // ---- bar sections ----
  const segsRaw = PH.map((q, i) => ({ i, q, s: starts[i], e: ends[i] }));
  segsRaw.push({ i: 0, q: PH[0], s: b[10], e: 1440, tail: true });
  const pulse = st.pulse;
  const labelW = c12 ? 60 : 38;
  let lastLabel = -1e9;
  const segs = segsRaw.map((s, si) => {
    const l = (s.s / 1440) * 100, w = ((s.e - s.s) / 1440) * 100;
    const px = (w / 100) * barW;
    const fill = fillOf(s.i);
    const under = !editing && selMin >= s.s && selMin < s.e;
    const x = (l / 100) * barW;
    const showTime = s.e - s.s > 0 && x - lastLabel >= labelW && (si === 0 || x <= barW - 24);
    if (showTime) lastLabel = x;
    return {
      key: si, l, label: s.q.label, time: showTime ? T(hhmm(s.s)) : '', tick: `left:${l}%`, pos: `left:${l}%;width:${w}%`,
      sky: s.q.sky.replace('linear-gradient(', 'linear-gradient(0deg,'),
      baseFx: fill < 1 ? 'filter: grayscale(1) brightness(0.9) contrast(0.8)' : '',
      fillW: `width:${fill * 100}%`, partial: fill > 0 && fill < 1, icon: ICON[s.q.key],
      iconOp: under ? 'opacity:0;transform:scale(0.35) translateY(6px)' : `opacity:${px > 34 ? 1 : 0}`,
      pulseAnim: pulse && pulse.i === si ? `animation: ${pulse.n % 2 ? 'segPulseA' : 'segPulseB'} 0.7s ease-out forwards` : '',
      pick: () => { if (editing) return; set({ viewMin: s.i === autoIdx && !s.tail ? null : (s.s + s.e) / 2, pulse: { i: si, n: (pulse ? pulse.n : 0) + 1 } }); },
      ctx: (ev) => { ev.preventDefault(); if (s.e - s.s > 0 && canRemove) set({ trash: s.i, active: null, pinned: false }); },
      zone: `left:${l}%;width:${w}%`,
    };
  });

  // ---- edit handles: removed times keep their two edges stuck together and move as one ----
  const groupOf = (k) => {
    let lo = k, hi = k;
    while (lo >= 1 && removed.includes(lo)) lo -= 1;
    while (hi <= 9 && removed.includes(hi + 1)) hi += 1;
    return [lo, hi];
  };
  // No handle for an edge inside a removed run, or one pinned to 00:00/24:00 because midnight
  // (and the times next to it) are removed.
  const pinnedToEnd = (k) => { for (let j = k + 1; j <= 10; j++) if (!removed.includes(j)) return false; return true; };
  const hidden = (k) => (k >= 1 && removed.includes(k)) || (removed.includes(0) && (k === 0 || pinnedToEnd(k)));
  const nextName = (k) => { let j = BOUND_PHASE(k); while (removed.includes(j) && j !== k) j = (j + 1) % 11; return PH[j].label; };
  const squeezedNear = (nb, k) => [k, (k + 1) % 11].find((j) => !removed.includes(j) && widthOf(nb, j) < 12);
  const active = st.active;
  const handles = b.map((m, k) => ({ k, m })).filter((hd) => !hidden(hd.k)).map(({ k, m }) => ({
    k, style: `left:${(m / 1440) * 100}%`, label: `${nextName(k)} starts at ${T(hhmm(m))}`,
    down: (e) => { e.preventDefault(); e.stopPropagation(); e.currentTarget.setPointerCapture?.(e.pointerId); set({ active: k, drag: 'edge', moved: false, x0: e.clientX, draft: T(hhmm(m)), trash: null, b: b.slice() }); },
  }));
  const sq = st.drag === 'edge' && active != null ? squeezedNear(b, active) : null;
  const trash = sq != null ? sq : st.trash;
  const showTrash = editing && trash != null && canRemove && !removed.includes(trash);

  const minuteAt = (e) => {
    const r = barRef.current.getBoundingClientRect();
    return Math.max(0, Math.min(1439, ((e.clientX - r.left) / r.width) * 1440));
  };
  const move = (e) => {
    const s = stRef.current;
    if (s.drag === 'sel') set({ viewMin: minuteAt(e) });
    else if (s.drag === 'edge' && s.active != null && (s.moved || Math.abs(e.clientX - s.x0) > 3)) {
      const m = Math.round(minuteAt(e) / 5) * 5;
      const cur = s.b;
      const [lo, hi] = groupOf(s.active);
      const min = lo === 0 ? 0 : cur[lo - 1];
      const max = hi === 10 ? 1440 : cur[hi + 1];
      const nb = cur.slice();
      for (let k = lo; k <= hi; k++) nb[k] = Math.max(min, Math.min(max, m));
      set({ b: nb, moved: true });
    }
  };
  const up = () => {
    const s = stRef.current;
    if (s.drag === 'sel') set({ drag: null, viewMin: Math.abs((s.viewMin ?? nowM) - nowM) < 4 ? null : s.viewMin });
    else if (s.drag === 'edge') {
      const s2 = s.active != null ? squeezedNear(s.b, s.active) : null;
      if (s.moved) saveTimes(s.b);
      set({ drag: null, pinned: !s.moved && s2 == null, active: s.moved ? null : s.active, ...(s2 != null ? { trash: s2, pinned: false, active: null } : {}) });
    }
  };
  // drop the local copy once the saved timeline comes back
  useEffect(() => { if (!st.drag && st.b && sameB(st.b, snap.bounds)) set({ b: undefined }); }, [snap.bounds.join(','), st.drag]);

  const removeTime = (j) => {
    if (removed.includes(j) || !canRemove) return;
    const rem = [...removed, j];
    // While the timeline follows the sun, close up from the sun's own times so it still does.
    const nb = collapseAll((sameB(b, sunB) ? sunRaw : b).slice(), rem);
    saveTimes(nb, rem);
    set({ b: nb, trash: null, active: null, pinned: false, viewMin: null, bump: (st.bump || 0) + 1 });
  };
  const restoreSome = (list) => {
    const left = removed.filter((j) => !list.includes(j));
    let nb;
    if (sameB(b, sunB)) nb = collapseAll(sunRaw.slice(), left);
    else {
      nb = b.slice();
      for (const j of list) { if (j === 0) { nb[0] = sunRaw[0]; nb[10] = sunRaw[10]; } else { nb[j - 1] = sunRaw[j - 1]; nb[j] = sunRaw[j]; } }
      for (let k = 1; k <= 10; k++) nb[k] = Math.min(1440, Math.max(nb[k], nb[k - 1]));
      for (let k = 1; k <= 10; k++) if (nb[k] < nb[k - 1] + 5 && !left.includes(k)) nb[k] = Math.min(1440, nb[k - 1] + 5);
      for (let k = 1; k <= 10; k++) nb[k] = Math.max(nb[k], nb[k - 1]);
      collapseAll(nb, left);
    }
    saveTimes(nb, left);
    set({ b: nb, trash: null, bump: (st.bump || 0) + 1 });
  };
  const setB = (k, m) => {
    const nb = b.slice();
    const [lo, hi] = groupOf(k);
    const min = lo === 0 ? 0 : nb[lo - 1], max = hi === 10 ? 1440 : nb[hi + 1];
    for (let i = lo; i <= hi; i++) nb[i] = Math.max(min, Math.min(max, m));
    return nb;
  };
  const applyDraft = () => {
    const m = parseTime(st.draft);
    if (m != null && active != null) { const nb = setB(active, m); saveTimes(nb); set({ b: nb, pinned: false, active: null }); }
  };

  // ---- balloon over the bar ----
  let balloon = null;
  if (st.drag === 'sel') {
    balloon = { title: '', time: T(hhmm(selMin)), sub: T(`${hhmm(starts[idx])} – ${hhmm(ends[idx])}`), left: `left:${(selMin / 1440) * 100}%` };
  } else if (active != null && (st.drag === 'edge' || st.pinned) && sq == null) {
    const dl = Math.round(b[active] - sunB[active]);
    balloon = { title: `${nextName(active)} starts`, time: T(hhmm(b[active])), sub: dl === 0 ? 'Matches the sun' : `${Math.abs(dl)} min ${dl > 0 ? 'later' : 'earlier'} than the sun`, left: `left:${(b[active] / 1440) * 100}%` };
  }
  const pinned = !!st.pinned && st.drag !== 'edge';

  // ---- arrows skip removed times ----
  const step = (d) => { const pos = Math.max(0, liveList.indexOf(idx)); const j = liveList[(pos + d + liveList.length) % liveList.length]; set({ viewMin: j === autoIdx ? null : centerOf(b, j) }); };

  const keyRef = useRef(null);
  keyRef.current = (e) => {
    if (e.target && /INPUT|SELECT|TEXTAREA/.test(e.target.tagName)) return;
    if (e.key === 'ArrowLeft' && !editing) { e.preventDefault(); step(-1); }
    else if (e.key === 'ArrowRight' && !editing) { e.preventDefault(); step(1); }
    else if (e.key === 'Escape') {
      if (st.trash != null || st.pinned) set({ trash: null, pinned: false, active: null });
      else if (editing) set({ editing: false, active: null });
      else if (st.top) set({ top: false });
      else set({ viewMin: null, dayKey: undefined });
    }
  };
  useEffect(() => { const f = (e) => keyRef.current(e); window.addEventListener('keydown', f); return () => window.removeEventListener('keydown', f); }, []);

  // ---- the scrubber's name tag fades a moment after it stops ----
  // (While live it's tied to "live", not the clock, so it doesn't pop up as the time moves on.)
  const pm = pill.current;
  const pillAt = st.viewMin ?? 'live';
  if (pm.at === null) pm.at = pillAt;
  const pillMoved = pillAt === 'live' || pm.at === 'live' ? pillAt !== pm.at : Math.abs(pm.at - pillAt) > 0.5;
  if (pillMoved || st.drag === 'sel') { pm.at = pillAt; pm.n += 1; }
  const pillAnim = st.drag === 'sel' ? 'opacity: 1; animation: none' : `animation: ${pm.n % 2 ? 'pillFadeA' : 'pillFadeB'} 1.15s ease forwards`;
  const grow = 'transform 0.22s cubic-bezier(0.3, 0.7, 0.2, 1.4), box-shadow 0.25s ease';
  const selAnim = st.drag === 'sel' ? `transition: ${grow}` : `transition: left 0.45s cubic-bezier(0.3, 0.7, 0.2, 1), ${grow}`;
  const barBump = st.drag ? 'transition: none' : 'transition: left 0.4s cubic-bezier(0.3, 0.7, 0.2, 1), width 0.4s cubic-bezier(0.3, 0.7, 0.2, 1)';
  const bumpAnim = st.bump ? `animation: ${st.bump % 2 ? 'barBumpA' : 'barBumpB'} 0.45s ease` : '';

  // ---- progress line ----
  const total = liveList.length;
  const todayMade = days[0] ? liveList.filter((j) => days[0].made[j]).length : 0;
  const S = snap.status;
  // "Check for new picture": "Checking…" until the background app answers, then its answer
  // for a few seconds.
  const SRC_NAMES = { bing: 'Bing', wikipedia: 'Wikipedia', apod: 'NASA', custom: 'your source' };
  const srcName = SRC_NAMES[cfg.source] || 'Bing';
  const sentAt = st.checkSent || 0;
  const nowS = Date.now() / 1000;
  const answered = (S.check_at || 0) >= sentAt - 1 && sentAt > 0 && (S.check_at || 0) > 0;
  // Still waiting: the first few seconds, or while the background app is busy (if it was already
  // working, that job does the checking and no separate answer comes).
  const checking = sentAt > 0 && !answered && (nowS - sentAt < 5 || S.busy) && nowS - sentAt < 900;
  useEffect(() => {
    if (!answered) return undefined;
    const t = setTimeout(() => force((n) => n + 1), Math.max(0, (S.check_at + 8.2 - Date.now() / 1000) * 1000));
    return () => clearTimeout(t);
  }, [S.check_at, answered]);
  const checkLabel = checking ? 'Checking…' : (answered && nowS - S.check_at < 8 ? S.check_result : 'Check for new picture');
  let etaText;
  if (S.busy && S.making && S.making_tier && S.making_tier !== snap.shown_tier) {
    etaText = `Remaking ${(TIER_INFO[S.making_tier] || {}).name || S.making_tier}'s set in the background · ${Math.round((S.progress || 0) * 100)}%`;
  } else if (S.busy && S.making) {
    const lbl = (PH.find((q) => q.key === S.making) || {}).label || '';
    etaText = `Making ${lbl} · ${todayMade} of ${total} made${S.eta_minutes != null ? ` · about ${Math.max(1, S.eta_minutes)} min left` : ''}`;
  } else if (S.busy) etaText = S.activity;
  else if (cfg.ai_paused) etaText = `Paused · ${todayMade} of ${total} made`;
  else if (S.waiting_for_power) etaText = `Waiting for the charger · ${todayMade} of ${total} made`;
  else if (days.length && todayMade >= total && days[0].date >= ymd(new Date())) etaText = 'All wallpapers ready for today';
  else if (days.length && todayMade >= total) etaText = cfg.run_mode === 'time' ? `Waiting for today's picture · made at ${T(cfg.run_at)}` : "Waiting for today's picture";
  else if (S.last_error) etaText = S.last_error.split('\n')[0].slice(0, 110);
  else if (cfg.run_mode === 'time') etaText = `New wallpapers are made at ${T(cfg.run_at)}`;
  else etaText = "Waiting for today's picture";
  const showPause = S.busy || cfg.ai_paused;

  // ---- past week strip: oldest left, newest right, the active one centred and bigger ----
  const topOpen = !!st.top;
  const n = days.length;
  const activeJ = n - 1 - dayI;
  const PITCH = 186, ITEM_W = 156;
  const stripW = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const strip = days.map((d, i) => ({ d, i })).reverse().map(({ d, i }, j) => {
    const dist = Math.abs(j - activeJ);
    const nm = dayNames(d.date);
    return {
      i, name: nm.name, date: nm.date, title: d.title || '', url: imgUrl(d.images[idx], true, d.versions && d.versions[idx]),
      place: `left:${j * PITCH}px;transform:scale(${dist === 0 ? 1.32 : dist === 1 ? 1.1 : 1});opacity:${dist > 3 ? 0.55 : 1}`,
      cap: dist === 0 ? 'opacity:1' : 'opacity:0.75',
    };
  });
  const dn = day ? dayNames(day.date) : { name: '', date: '' };
  const nowD = new Date();
  const todayLine = `${WEEKDAYS[nowD.getDay()]}, ${MONTHS[nowD.getMonth()]} ${nowD.getDate()}`;
  const edited = !sameB(b, sunB);
  const restoreList = removed.slice().sort((x, y) => x - y);
  const rangeEnd = idx === 0 && selMin < b[0] ? ends[0] : ends[idx];

  const glass = 'background: rgba(10,12,18,0.4); backdrop-filter: blur(8px)';
  return html`
  <div style="position: absolute; inset: 0; overflow: hidden; background: #0b0d12; color: #f1f3f8; font-family: Inter, system-ui, sans-serif">
    <div style="position: absolute; inset: 0; background: ${p.sky}; transition: background 1.1s"></div>
    <div class="layers">${fl.layers.map((l, i) => html`<div key=${l.n} class=${'layer' + (l.loaded ? ' on' : '')} style="z-index: ${i + 1}; background-image: url('${l.url}')">
      <img src=${l.url} alt="" style="display:none" onLoad=${() => { if (!l.loaded) { l.loaded = true; force((x) => x + 1); } }} />
    </div>`)}</div>
    ${!day ? html`<div style="position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; font-size: 15px; color: rgba(255,255,255,0.8); text-shadow: 0 1px 4px rgba(0,0,0,0.6)">No picture yet. Today's picture downloads as soon as the background app is running.</div>` : null}
    <div style="position: absolute; inset: 0; z-index: 50; pointer-events: none">
      <div style="position: absolute; inset: 0; background: radial-gradient(ellipse 75% 70% at 50% 45%, rgba(0,0,0,0) 55%, rgba(0,0,0,0.38) 100%)"></div>
      <div style="position: absolute; left: 0; right: 0; top: 0; height: 70px; background: linear-gradient(180deg, rgba(0,0,0,0.28), rgba(0,0,0,0))"></div>
      <div style="position: absolute; left: 0; right: 0; bottom: 0; height: 300px; opacity: 0.8; transition: background 1.1s; background: linear-gradient(0deg, ${horizon}cc 0%, ${horizon}55 35%, ${horizon}00 100%)"></div>
      <div style="position: absolute; left: 0; right: 0; bottom: 0; height: 160px; background: linear-gradient(0deg, rgba(8,10,16,0.5) 0%, rgba(8,10,16,0) 100%)"></div>
    </div>
    <div style="position: absolute; inset: 0; z-index: 60">
    <${DragStrip} />
    <div style="position: absolute; top: 34px; left: 36px; text-shadow: 0 1px 4px rgba(0,0,0,0.55)">
      <div style="display: flex; gap: 10px; align-items: center; font-size: 13px; letter-spacing: 0.08em; text-transform: uppercase; color: #ffffff">
        ${day ? html`<span>${dayI === 0 ? "Today's image" : `${dn.date} image`}${day.title ? ` · ${day.title}` : ''}</span>` : null}
      </div>
      <div style="font-size: 44px; font-weight: 700; line-height: 1.1; margin-top: 6px">${p.label}</div>
      <div style="font-size: 15px; color: #ffffff; margin-top: 4px">${T(`${hhmm(starts[idx])} – ${hhmm(rangeEnd)}`)}</div>
      ${dayI !== 0 ? html`<button onClick=${() => set({ dayKey: undefined })} style="margin-top: 10px; padding: 7px 14px; min-height: 34px; border-radius: 999px; border: 1px solid rgba(255,255,255,0.4); background: rgba(10,12,18,0.55); backdrop-filter: blur(8px); color: #ffffff; font: 600 13px Inter, sans-serif; cursor: pointer; text-shadow: none">Back to today's image</button>` : null}
    </div>
    <div class="hz" style="position: absolute; left: 0; top: 150px; bottom: 190px; width: 140px; display: flex; align-items: center; padding-left: 24px; box-sizing: border-box"><button class="arr" aria-label="Previous wallpaper" onClick=${() => step(-1)} style="width: 60px; height: 60px; border-radius: 50%; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; cursor: pointer; display: flex; align-items: center; justify-content: center"><svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M15 5l-7 7 7 7"></path></svg></button></div>
    <div class="hz" style="position: absolute; right: 0; top: 150px; bottom: 190px; width: 140px; display: flex; align-items: center; justify-content: flex-end; padding-right: 24px; box-sizing: border-box"><button class="arr" aria-label="Next wallpaper" onClick=${() => step(1)} style="width: 60px; height: 60px; border-radius: 50%; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; cursor: pointer; display: flex; align-items: center; justify-content: center"><svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M9 5l7 7-7 7"></path></svg></button></div>

    <div style="position: absolute; left: 40px; right: 40px; bottom: 26px; display: flex; flex-direction: column">
      <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 8px; min-height: 34px">
        ${editing
          ? html`<div style="font-size: 13px; color: #ffffff; text-shadow: 0 1px 3px rgba(0,0,0,0.6)"><strong>Editing times.</strong> Drag an edge, click one to type a time, or right-click a section to remove it.</div>`
          : html`<div style="font-size: 13px; color: #e6eaf2; text-shadow: 0 1px 3px rgba(0,0,0,0.6)">${todayLine} · drag the marker or click a time</div>`}
        <div style="display: flex; gap: 8px; align-items: center">
          ${live
            ? html`<div style="display: flex; align-items: center; gap: 8px; padding: 7px 14px; border-radius: 999px; background: rgba(10,12,18,0.6); backdrop-filter: blur(8px); font-size: 13px; font-weight: 500"><span style="width: 8px; height: 8px; border-radius: 50%; background: #5ad38a"></span>Live · following the sun</div>`
            : html`<button onClick=${() => set({ viewMin: null, dayKey: undefined })} class="gbtn" style="display: flex; align-items: center; gap: 8px; padding: 7px 16px; min-height: 34px; border-radius: 999px; border: 1px solid ${a.ring}99; background: linear-gradient(180deg, rgba(255,255,255,0.2), rgba(255,255,255,0.04)), ${a.acc}52; backdrop-filter: blur(12px) saturate(1.5); box-shadow: 0 4px 12px rgba(0,0,0,0.22), inset 0 1px 0 rgba(255,255,255,0.35); color: #ffffff; text-shadow: 0 1px 2px rgba(0,0,0,0.55); font: 600 13px Inter, sans-serif; cursor: pointer"><${Icon} d="M4 12a8 8 0 1 0 3-6.2M4 4v4h4" size="14" sw="2.4" />Back to live time</button>`}
          ${editing && edited ? html`<button class="gbtn" onClick=${() => { setCfg({ custom_times: [] }); set({ b: sunB, active: null, pinned: false, trash: null }); }} style="display: flex; align-items: center; gap: 8px; padding: 7px 16px; min-height: 34px; border-radius: 999px; border: 1px solid rgba(140,240,225,0.6); background: linear-gradient(180deg, rgba(255,255,255,0.2), rgba(255,255,255,0.04)), rgba(60,196,180,0.32); backdrop-filter: blur(12px) saturate(1.5); box-shadow: 0 4px 12px rgba(0,0,0,0.22), inset 0 1px 0 rgba(255,255,255,0.35); color: #ffffff; text-shadow: 0 1px 2px rgba(0,0,0,0.55); font: 600 13px Inter, sans-serif; cursor: pointer"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="4"></circle><path d="M12 2v3M12 19v3M2 12h3M19 12h3"></path></svg>Match the sun again</button>` : null}
          ${editing && removed.length ? html`<div class="rst" style="position: relative">
            <div class="rlist" role="menu" aria-label="Restore one time of day">
              <div style="padding: 8px; border-radius: 14px; background: rgba(18,22,34,0.82); backdrop-filter: blur(16px) saturate(1.2); border: 1px solid rgba(255,255,255,0.22); box-shadow: 0 12px 30px rgba(0,0,0,0.45); display: flex; flex-direction: column; gap: 2px; min-width: 210px">
                <div style="padding: 4px 8px 6px; font-size: 11px; color: #c9d0de">Restore just one</div>
                ${restoreList.map((j) => html`<button role="menuitem" class="ritem" onClick=${(e) => { e.stopPropagation(); restoreSome([j]); }} style="display: flex; align-items: center; gap: 10px; width: 100%; padding: 8px 10px; min-height: 36px; border: 0; border-radius: 9px; background: transparent; color: #ffffff; font: 500 13px Inter, sans-serif; cursor: pointer; text-align: left"><${Icon} d=${ICON[PH[j].key]} /><span style="flex: 1">${PH[j].label}</span><span style="font-size: 11px; color: #c9d0de">Restore</span></button>`)}
              </div>
            </div>
            <button title="Click to restore all, or hover to pick one" onClick=${() => restoreSome(removed)} style="display: flex; align-items: center; gap: 8px; padding: 7px 16px; min-height: 34px; border-radius: 999px; border: 1px solid rgba(255,255,255,0.45); background: rgba(10,12,18,0.5); backdrop-filter: blur(8px); color: #ffffff; font: 600 13px Inter, sans-serif; cursor: pointer"><${Icon} d="M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5" size="14" sw="2.4" />Restore removed times (${removed.length})</button>
          </div>` : null}
        </div>
      </div>
      <div style="display: flex; gap: 14px; align-items: flex-start">
        <div ref=${barRef} onPointerMove=${move} onPointerUp=${up} onPointerCancel=${up} style="position: relative; flex: 1; height: 76px; touch-action: none">
          <div style="position: absolute; left: 0; right: 0; top: 0; height: 52px; border-radius: 14px; overflow: hidden; ${bumpAnim}; background: rgba(255,255,255,0.03); backdrop-filter: blur(16px) saturate(1.35); border: 1px solid rgba(255,255,255,0.3); box-shadow: 0 10px 24px rgba(0,0,0,0.24), 0 2px 6px rgba(0,0,0,0.16)">
            ${segs.map((s) => html`<div key=${'s' + s.key} class="segw" style="position: absolute; top: 0; bottom: 0; overflow: hidden; ${barBump}; ${s.pos}; ${editing ? 'pointer-events:none' : ''}">
                <button aria-label=${'Show ' + s.label} onClick=${s.pick} class="seg" style="position: absolute; inset: 0; border: 0; padding: 0; cursor: pointer; opacity: 0.3; background: ${s.sky}; transition: filter 0.5s; ${s.baseFx}"></button>
                ${s.partial ? html`<div style="position: absolute; left: 0; top: 0; bottom: 0; opacity: 0.34; background: ${s.sky}; box-shadow: 2px 0 8px rgba(255,255,255,0.7); pointer-events: none; transition: width 0.6s ease; ${s.fillW}"></div>` : null}
                <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="position: absolute; left: 50%; top: 50%; margin: -11px 0 0 -11px; filter: drop-shadow(0 1px 2px rgba(0,0,0,0.7)); pointer-events: none; transition: opacity 0.35s ease, transform 0.45s cubic-bezier(0.3, 0.7, 0.2, 1.4); ${s.iconOp}"><path d=${s.icon}></path></svg>
                ${s.pulseAnim ? html`<div key=${'p' + pulse.n} class="pulse" style=${s.pulseAnim}></div>` : null}
              </div>`)}
            ${segs.filter((s) => s.l > 0.05 && s.l < 99.95).map((s) => html`<div key=${'t' + s.key} style="position: absolute; top: 0; bottom: 0; width: 1px; background: rgba(255,255,255,0.5); pointer-events: none; ${barBump}; ${s.tick}"></div>`)}
            <div style="position: absolute; inset: 0; pointer-events: none; border-radius: 14px; background: linear-gradient(180deg, rgba(255,255,255,0.24) 0%, rgba(255,255,255,0.07) 45%, rgba(255,255,255,0) 56%, rgba(255,255,255,0.04) 100%), url(&quot;data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='120' height='120'%3E%3Cfilter id='n'%3E%3CfeTurbulence type='fractalNoise' baseFrequency='0.9' numOctaves='2' stitchTiles='stitch'/%3E%3C/filter%3E%3Crect width='120' height='120' filter='url(%23n)' opacity='0.5'/%3E%3C/svg%3E&quot;); background-blend-mode: normal, overlay; opacity: 0.6; box-shadow: inset 0 1px 0 rgba(255,255,255,0.55), inset 0 0 12px rgba(255,255,255,0.06)"></div>
          </div>
          ${segs.map((s) => html`<div key=${'l' + s.key} style="position: absolute; top: 58px; font-size: 11px; color: #e6eaf2; transform: translateX(3px); pointer-events: none; text-shadow: 0 1px 2px rgba(0,0,0,0.6); ${barBump}; ${s.tick}">${s.time}</div>`)}
          ${!editing ? html`
            ${dayI === 0 ? html`<div style="position: absolute; top: -3px; height: 58px; width: 3px; margin-left: -1px; background: #ffffff; border-radius: 2px; box-shadow: 0 0 10px rgba(255,255,255,0.9); pointer-events: none; left: ${(nowM / 1440) * 100}%"></div>` : null}
            <button class=${'mark' + (st.drag === 'sel' ? ' grabbed' : '')} aria-label="Time marker, drag to scrub through the day" onPointerDown=${(e) => { e.preventDefault(); e.stopPropagation(); e.currentTarget.setPointerCapture?.(e.pointerId); set({ drag: 'sel' }); }} style="position: absolute; top: -4px; height: 60px; width: 28px; margin-left: -14px; padding: 0; border: 1.5px solid ${a.ring}b3; border-radius: 11px; background: linear-gradient(180deg, rgba(255,255,255,0.26) 0%, rgba(255,255,255,0.06) 48%, rgba(255,255,255,0.01) 52%, rgba(255,255,255,0.09) 100%), ${a.acc}1f; backdrop-filter: blur(6px) saturate(1.5); box-shadow: 0 0 0 1px rgba(0,0,0,0.14), 0 4px 10px rgba(0,0,0,0.22), 0 0 12px ${a.glow}, inset 0 1px 0 rgba(255,255,255,0.45); cursor: grab; touch-action: none; ${selAnim}; left: ${(selMin / 1440) * 100}%">${PH.map((q) => html`<svg key=${q.key} width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="position: absolute; left: 50%; top: 50%; margin: -9px 0 0 -9px; filter: drop-shadow(0 1px 2px rgba(0,0,0,0.75)); pointer-events: none; transition: opacity 0.35s ease, transform 0.45s cubic-bezier(0.3, 0.7, 0.2, 1.4); ${q.key === p.key ? 'opacity:1;transform:scale(1)' : 'opacity:0;transform:scale(0.35)'}"><path d=${ICON[q.key]}></path></svg>`)}</button>
            <div key=${'pill' + (pm.n % 2)} style="position: absolute; top: -30px; transform: translateX(-50%); padding: 3px 10px; border-radius: 8px; background: linear-gradient(180deg, rgba(255,255,255,0.18), rgba(255,255,255,0.04)), ${a.acc}52; backdrop-filter: blur(12px) saturate(1.5); color: #ffffff; text-shadow: 0 1px 2px rgba(0,0,0,0.55); border: 1px solid ${a.ring}99; ${pillAnim}; font-size: 12px; font-weight: 600; white-space: nowrap; pointer-events: none; box-shadow: 0 4px 12px rgba(0,0,0,0.22), inset 0 1px 0 rgba(255,255,255,0.35); ${selAnim}; left: ${(selMin / 1440) * 100}%">${p.label}</div>
          ` : null}
          ${editing ? segs.map((s) => html`<div key=${'z' + s.key} class="zone" title=${'Right-click to remove ' + s.label} onContextMenu=${s.ctx} onClick=${() => set({ trash: null })} style="position: absolute; top: 0; height: 52px; ${s.zone}"></div>`) : null}
          ${editing ? handles.map((hd) => html`<button key=${'h' + hd.k} class="hdl" aria-label=${hd.label} onPointerDown=${hd.down} style="position: absolute; top: -8px; width: 16px; height: 68px; margin-left: -8px; padding: 0; border-radius: 8px; border: 1px solid rgba(255,255,255,0.8); background: rgba(255,255,255,0.55); backdrop-filter: blur(10px); box-shadow: 0 4px 12px rgba(0,0,0,0.45); cursor: ew-resize; touch-action: none; display: flex; align-items: center; justify-content: center; gap: 2px; ${hd.style}"><span style="width: 2px; height: 22px; background: rgba(20,24,36,0.6); border-radius: 1px"></span><span style="width: 2px; height: 22px; background: rgba(20,24,36,0.6); border-radius: 1px"></span></button>`) : null}
          ${showTrash ? html`<div class="trash" role="dialog" aria-label=${'Remove ' + PH[trash].label} style="position: absolute; z-index: 6; bottom: calc(100% + 52px); transform: translateX(-50%); padding: 12px 14px; border-radius: 16px; background: rgba(150,28,24,0.72); backdrop-filter: blur(16px) saturate(1.3); border: 1px solid rgba(255,160,150,0.55); box-shadow: 0 12px 30px rgba(0,0,0,0.45); white-space: nowrap; left: ${(centerOf(b, trash) / 1440) * 100}%">
              <div style="position: absolute; left: 50%; top: 100%; width: 2px; height: 50px; margin-left: -1px; background: linear-gradient(180deg, rgba(255,140,130,0.8), rgba(255,140,130,0.15))"></div>
              <div style="position: absolute; left: 50%; bottom: -8px; width: 14px; height: 14px; margin-left: -7px; transform: rotate(45deg); background: rgba(130,24,20,0.9); border-right: 1px solid rgba(255,160,150,0.55); border-bottom: 1px solid rgba(255,160,150,0.55)"></div>
              <div style="font-size: 13px; color: #ffe1dc; margin-bottom: 8px">Skip <strong style="color: #ffffff">${PH[trash].label}</strong> every day?</div>
              <div style="display: flex; gap: 8px">
                <button class="rmv" onClick=${() => removeTime(trash)} style="display: flex; align-items: center; gap: 6px; padding: 7px 12px; min-height: 34px; border-radius: 8px; border: 0; background: #e5483a; color: #ffffff; font: 600 13px Inter, sans-serif; cursor: pointer"><${Icon} d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3" size="16" sw="2" />Remove from timeline</button>
                <button onClick=${() => set({ trash: null })} style="padding: 7px 12px; min-height: 34px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.4); background: transparent; color: #ffffff; font: 500 13px Inter, sans-serif; cursor: pointer">Keep</button>
              </div>
            </div>` : null}
          ${balloon ? html`<div style="position: absolute; z-index: 5; bottom: calc(100% + 52px); transform: translateX(-50%); min-width: 190px; padding: 12px 16px; border-radius: 16px; pointer-events: auto; background: rgba(22,26,40,0.55); backdrop-filter: blur(18px) saturate(1.4); border: 1px solid rgba(255,255,255,0.28); box-shadow: 0 12px 30px rgba(0,0,0,0.4); ${balloon.left}">
              <div style="position: absolute; left: 50%; top: 100%; width: 2px; height: 50px; margin-left: -1px; background: linear-gradient(180deg, rgba(255,255,255,0.7), rgba(255,255,255,0.2))"></div>
              <div style="position: absolute; left: 50%; bottom: -8px; width: 14px; height: 14px; margin-left: -7px; transform: rotate(45deg); background: rgba(30,34,50,0.85); border-right: 1px solid rgba(255,255,255,0.28); border-bottom: 1px solid rgba(255,255,255,0.28)"></div>
              ${balloon.title ? html`<div style="font-size: 12px; color: #d5dae6">${balloon.title}</div>` : null}
              ${!pinned ? html`<div style="font-size: 28px; font-weight: 700; line-height: 1.2">${balloon.time}</div>` : html`
                <div style="display: flex; gap: 8px; align-items: center; margin-top: 4px">
                  <label style="position: absolute; width: 1px; height: 1px; overflow: hidden" for="tm">Start time</label>
                  <input id="tm" value=${st.draft || ''} onInput=${(e) => set({ draft: e.target.value })} onKeyDown=${(e) => { if (e.key === 'Enter') { e.preventDefault(); applyDraft(); } if (e.key === 'Escape') set({ pinned: false, active: null }); }} inputmode="numeric" style="width: ${c12 ? 130 : 92}px; padding: 4px 8px; font: 700 24px Inter, sans-serif; color: #ffffff; background: rgba(255,255,255,0.12); border: 1px solid rgba(255,255,255,0.4); border-radius: 8px" />
                  <button onClick=${applyDraft} style="padding: 8px 12px; min-height: 38px; border-radius: 8px; border: 0; background: #ffffff; color: #141824; font: 600 13px Inter, sans-serif; cursor: pointer">Set</button>
                  <button aria-label="Close" onClick=${() => set({ pinned: false, active: null })} style="width: 32px; height: 32px; border-radius: 8px; border: 0; background: transparent; color: #d5dae6; cursor: pointer; font-size: 18px">×</button>
                </div>`}
              <div style="display: flex; justify-content: space-between; gap: 12px; margin-top: 4px; font-size: 12px; color: #d5dae6"><span>${balloon.sub}</span>
                ${pinned ? html`<button onClick=${() => { const nb = setB(active, sunB[active]); saveTimes(nb); set({ b: nb, pinned: false, active: null }); }} style="border: 0; padding: 0; background: transparent; color: #7fe3d6; font: 500 12px Inter, sans-serif; cursor: pointer; text-decoration: underline">Match the sun</button>` : null}
              </div>
            </div>` : null}
        </div>
        <div style="position: relative; flex: none"><button onClick=${() => set({ editing: !editing, active: null, pinned: false, drag: null, trash: null })} aria-label="Edit the times of day" title=${editing ? 'Done editing' : 'Edit the times of day'} style="flex: none; width: 52px; height: 52px; border-radius: 14px; border: 1px solid rgba(255,255,255,0.3); ${editing ? 'background: #ffffff; color: #141824' : 'background: rgba(255,255,255,0.18); color: #ffffff'}; backdrop-filter: blur(16px); box-shadow: 0 10px 24px rgba(0,0,0,0.45); cursor: pointer; display: flex; align-items: center; justify-content: center">
            ${editing ? html`<${Icon} d="M5 12l5 5 9-10" size="20" sw="2.4" />` : html`<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16v4z"></path><path d="M13.5 6.5l4 4"></path></svg>`}
          </button>
          <button class="gear" onClick=${() => setPage('settings')} aria-label="Settings" title="Settings" style="position: absolute; top: 60px; left: 0; width: 52px; height: 40px; border-radius: 12px; border: 1px solid rgba(255,255,255,0.3); background: rgba(255,255,255,0.14); backdrop-filter: blur(16px); color: #ffffff; display: flex; align-items: center; justify-content: center; box-shadow: 0 8px 18px rgba(0,0,0,0.35); cursor: pointer; padding: 0"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"></circle><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"></path></svg></button>
        </div>
      </div>
      <div style="position: relative; z-index: 20; display: flex; gap: 12px; align-items: center; justify-content: space-between; margin-top: 4px; margin-right: 66px">
        <div style="font-size: 12px; color: #e6eaf2; text-shadow: 0 1px 2px rgba(0,0,0,0.6)">${etaText}</div>
        <div style="display: flex; gap: 8px">
          ${showPause ? html`<button onClick=${() => setCfg({ ai_paused: !cfg.ai_paused })} class="pill" style="display: flex; align-items: center; gap: 6px; padding: 6px 12px; min-height: 32px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; font: 500 12px Inter, sans-serif; cursor: pointer">${cfg.ai_paused ? 'Resume' : 'Pause'}</button>` : null}
          ${editing ? html`
          <${ModelPicker} snap=${snap} cfg=${cfg} setCfg=${setCfg} glass=${glass} setPage=${setPage} />
          <button onClick=${() => { if (checking) return; set({ checkSent: Date.now() / 1000 }); setTimeout(() => force((n) => n + 1), 5500); invoke('command', { cmd: 'check' }); }} title=${'Looks for a new picture from ' + srcName + ' right now'} class="pill" style="display: flex; align-items: center; gap: 6px; padding: 6px 12px; min-height: 32px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; font: 500 12px Inter, sans-serif; cursor: ${checking ? 'default' : 'pointer'}"><${Icon} d="M12 4v11M7 10l5 5 5-5M5 20h14" size="13" sw="2.4" />${checkLabel}</button>
          ${day ? html`<button onClick=${() => invoke('command', { cmd: `regenerate-phase ${p.key} ${day.folder}` })} title=${`Makes a new ${p.label} picture for ${dayI === 0 ? 'today' : 'this day'}, keeping the others`} class="pill" style="display: flex; align-items: center; gap: 6px; padding: 6px 12px; min-height: 32px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; font: 500 12px Inter, sans-serif; cursor: pointer"><${Icon} d="M21 12a9 9 0 1 1-3-6.7L21 8M21 3v5h-5" size="13" sw="2.4" />${S.busy && S.making === p.key ? `Remaking ${p.label}…` : `Remake ${p.label}`}</button>` : null}
          ${days.length ? html`<button onClick=${() => { setCfg({ ai_paused: false }); invoke('command', { cmd: 'regenerate' }); }} title="Makes today's set again from scratch" class="pill" style="display: flex; align-items: center; gap: 6px; padding: 6px 12px; min-height: 32px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.35); ${glass}; color: #ffffff; font: 500 12px Inter, sans-serif; cursor: pointer"><${Icon} d="M21 12a9 9 0 1 1-3-6.7L21 8M21 3v5h-5" size="13" sw="2.4" />Remake today's set</button>` : null}`
          : null}
        </div>
      </div>
    </div>

    <div style="position: absolute; z-index: 7; left: 0; right: 0; top: 0; height: 262px; background: rgba(14,17,26,0.6); backdrop-filter: blur(18px) saturate(1.2); border-bottom: 1px solid rgba(255,255,255,0.22); box-shadow: 0 14px 40px rgba(0,0,0,0.45); overflow: hidden; transition: transform 0.35s cubic-bezier(0.3, 0.7, 0.2, 1); transform: translateY(${topOpen ? '0' : '-100%'})">
      <div style="position: absolute; left: 30px; right: 30px; top: 12px; display: flex; justify-content: space-between; font-size: 12px; color: #d5dae6"><span><strong style="color: #ffffff">Past week</strong> · older ← → newer · each shown at ${p.label}</span><span style="margin-right: 150px">Kept for ${cfg.keep_days} days (change in Settings)</span></div>
      ${dayI > 0 ? html`<button class="jump" onClick=${() => set({ dayKey: undefined })} style="position: absolute; z-index: 3; top: 34px; left: 50%; transform: translateX(-50%); display: flex; align-items: center; gap: 6px; padding: 4px 12px; min-height: 26px; border-radius: 999px; border: 1px solid rgba(255,255,255,0.4); background: rgba(255,255,255,0.16); color: #ffffff; font: 600 12px Inter, sans-serif; cursor: pointer">Jump to latest <${Icon} d="M5 5l7 7-7 7M13 5l7 7-7 7" size="12" sw="2.4" /></button>` : null}
      <button aria-label="Older wallpaper" onClick=${() => set(pickDay(Math.min(n - 1, dayI + 1)))} style="position: absolute; top: 74px; width: 44px; height: 44px; border-radius: 50%; border: 1px solid rgba(255,255,255,0.35); background: rgba(10,12,18,0.5); color: #ffffff; display: flex; align-items: center; justify-content: center; z-index: 2; left: 20px; ${dayI < n - 1 ? 'opacity:1;cursor:pointer' : 'opacity:0.3;cursor:default'}"><${Icon} d="M15 5l-7 7 7 7" size="22" sw="2.2" /></button>
      <button aria-label="Newer wallpaper" onClick=${() => set(pickDay(dayI - 1))} style="position: absolute; top: 74px; width: 44px; height: 44px; border-radius: 50%; border: 1px solid rgba(255,255,255,0.35); background: rgba(10,12,18,0.5); color: #ffffff; display: flex; align-items: center; justify-content: center; z-index: 2; right: 20px; ${dayI > 0 ? 'opacity:1;cursor:pointer' : 'opacity:0.3;cursor:default'}"><${Icon} d="M9 5l7 7-7 7" size="22" sw="2.2" /></button>
      <div style="position: absolute; left: 0; top: 64px; height: 160px; width: 100%; transition: transform 0.5s cubic-bezier(0.3, 0.7, 0.2, 1); transform: translateX(${stripW / 2 - ITEM_W / 2 - activeJ * PITCH}px)">
        ${strip.map((d) => html`<button key=${d.i} onClick=${() => set(pickDay(d.i))} aria-label=${`Use ${d.date} image, ${d.title}`} style="position: absolute; top: 18px; width: 156px; padding: 0; border: 0; background: transparent; color: #ffffff; cursor: pointer; text-align: center; font-family: inherit; transform-origin: 50% 40%; transition: transform 0.5s cubic-bezier(0.3, 0.7, 0.2, 1), opacity 0.5s; ${d.place}">
            <div style="position: relative; height: 88px; border-radius: 10px; overflow: hidden; box-shadow: 0 8px 20px rgba(0,0,0,0.5); background: ${p.sky} center/cover"><div style="position: absolute; inset: 0; background: url('${d.url}') center/cover"></div></div>
            <div style="margin-top: 5px; font-size: 12px; font-weight: 600; transition: opacity 0.5s; ${d.cap}">${d.name}</div>
            <div style="font-size: 10px; color: #c9d0de; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; transition: opacity 0.5s; ${d.cap}">${d.title}</div>
          </button>`)}
      </div>
    </div>
    <button class="wk" onClick=${() => set({ top: !topOpen })} aria-expanded=${topOpen} style="position: absolute; z-index: 8; left: 50%; transform: translateX(-50%); display: flex; align-items: center; gap: 8px; padding: 6px 14px; min-height: 32px; border-radius: 999px; border: 1px solid rgba(255,255,255,0.3); background: rgba(10,12,18,0.45); backdrop-filter: blur(10px); color: #ffffff; font: 600 12px Inter, sans-serif; cursor: pointer; top: ${topOpen ? 246 : 12}px"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="5" width="18" height="16" rx="2"></rect><path d="M3 10h18M8 3v4M16 3v4"></path></svg>${topOpen ? 'Hide past week' : 'Past week'}</button>
    <${WindowButtons} fg="#ffffff" />
    </div>
  </div>`;
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------
function Settings({ snap, cfg, setCfg, setPage, poll }) {
  const [zip, setZip] = useState(cfg.zipcode || '');
  const [zipMsg, setZipMsg] = useState('');
  const [testMsg, setTestMsg] = useState('');
  const [runAtText, setRunAtText] = useState(null);
  // What's being typed in the source box and the "Keep for" box. Kept apart from the settings
  // (the once-a-second refresh would wipe it) and saved on Enter or when the box loses focus.
  // The refs let the button handlers see the latest text.
  const [custDraft, setCustDraftState] = useState(null);
  const [daysDraft, setDaysDraftState] = useState(null);
  const custRef = useRef(null);
  const daysRef = useRef(null);
  const setCustDraft = (v) => { custRef.current = v; setCustDraftState(v); };
  const setDaysDraft = (v) => { daysRef.current = v; setDaysDraftState(v); };
  const commitCust = () => { const v = custRef.current; if (v == null) return; setCustDraft(null); setCfg({ custom_source: v.trim() }); };
  const c12 = !!cfg.clock_12h;
  const T = (s) => (c12 ? to12(s) : s);
  const removed = cfg.removed || [];
  useEffect(() => {
    const f = (e) => { if (e.key === 'Escape' && !(e.target && /INPUT|SELECT|TEXTAREA/.test(e.target.tagName))) setPage('overview'); };
    window.addEventListener('keydown', f);
    return () => window.removeEventListener('keydown', f);
  }, []);

  // colours follow the time of day right now
  const key = PH[phaseAt(snap.bounds, snap.now_min)].key;
  const p = PH.find((q) => q.key === key);
  const s = skyStops(p);
  const light = LIGHT.includes(key);
  const vars = light
    ? '--fg:#132033;--fg2:#3d4a60;--card:rgba(255,255,255,0.55);--cardB:rgba(255,255,255,0.75);--input:rgba(255,255,255,0.7);--inputB:rgba(19,32,51,0.25);--line:rgba(19,32,51,0.12);--link:#1d4fb8'
    : '--fg:#f1f3f8;--fg2:#c3cadb;--card:rgba(12,16,30,0.5);--cardB:rgba(255,255,255,0.14);--input:rgba(255,255,255,0.08);--inputB:rgba(255,255,255,0.28);--line:rgba(255,255,255,0.12);--link:#b9c8ff';
  const a = accOf(key);
  const seg = (on) => (on ? `background:${a.acc};color:${a.text};box-shadow:0 2px 10px rgba(0,0,0,0.3), inset 0 0 0 1px rgba(19,32,51,0.28)` : 'background:transparent;color:var(--fg2)');

  // ---- the model in use ----
  const rec = snap.hw ? snap.hw.recommended : 'basic';
  const inUse = cfg.model_tier === 'auto' ? rec : cfg.model_tier;
  const S = snap.status;
  const models = snap.tiers.map((t) => {
    const info = TIER_INFO[t.key] || { name: t.label, sub: '', vramText: '', qText: '' };
    const downloading = S.install_tier === t.key;
    const builtIn = t.key === 'basic';
    const isUse = t.key === inUse;
    return {
      ...t, ...info, downloading, isUse, builtIn,
      canRemove: t.installed && !builtIn && !downloading && !isUse,
      canInstall: !t.installed && !downloading,
      status: isUse && !t.installed ? `In use once downloaded · ${t.gb} GB download` : t.installed ? (builtIn ? 'Built in' : `Installed · ${t.gb} GB`) : `Not installed · ${t.gb} GB download`,
      dlText: S.install_text || 'Downloading…', dlBar: `width:${Math.round((S.install_progress || 0) * 100)}%`,
      use: () => { if (!t.installed && !downloading) invoke('command', { cmd: `install ${t.key}` }); setCfg({ model_tier: t.key }); },
      install: (e) => { e.stopPropagation(); invoke('command', { cmd: `install ${t.key}` }); },
      cancel: (e) => { e.stopPropagation(); invoke('command', { cmd: 'cancel-install' }); },
      remove: (e) => { e.stopPropagation(); invoke('command', { cmd: `uninstall ${t.key}` }); setTimeout(poll, 400); },
      canRemake: t.installed && !downloading,
      remake: (e) => { e.stopPropagation(); invoke('command', { cmd: `regenerate-tier ${t.key}` }); },
    };
  });
  const basic = inUse === 'basic';
  const hw = snap.hw;
  const gpuLine = hw ? (hw.name ? `Your GPU: ${hw.name}${hw.vram ? ` · ${Math.round(hw.vram)} GB` : ''}. Heavier models look better but take longer.` : 'No supported graphics card found, so colour grading is the best fit. Heavier models look better but take longer.') : 'Checking your graphics card…';

  // ---- "what tonight looks like" ----
  const quick = cfg.interim === 'quick';
  const runMode = cfg.run_mode === 'time' ? 'time' : 'asap';
  const runAtM = parseTime(cfg.run_at) ?? 240;
  const liveCount = 11 - removed.filter((j) => j < 11).length;
  const RUN_MIN = Math.max(1, Math.round(((TIER_INFO[inUse] || TIER_INFO.basic).secs * liveCount) / 60));
  const from = 22 * 60;
  const rel = (m) => (((m - from) % 1440) + 1440) % 1440;
  const arrive = rel(0);
  const start = runMode === 'asap' ? arrive : Math.max(arrive, rel(runAtM));
  const end = start + RUN_MIN;
  const span = Math.max(7 * 60, end + 150);
  const pc = (x, y) => `left:${(x / span) * 100}%;width:${((y - x) / span) * 100}%`;
  const at = (m) => `left:${(m / span) * 100}%`;
  const clock = (r) => hhmm(from + r);
  const wait = start > arrive;
  const BG = {
    old: 'background: linear-gradient(90deg, rgba(70,80,110,0.75), rgba(90,100,130,0.75))',
    quick: 'background: repeating-linear-gradient(135deg, rgba(255,255,255,0.45) 0 8px, rgba(255,255,255,0.28) 8px 16px)',
    ai: `background: linear-gradient(90deg, ${quick ? 'rgba(255,255,255,0.4)' : 'rgba(130,140,170,0.55)'}, #22356f 30%, #3b3f78 70%, #c98a7a); background-size: 200% 100%; animation: aiShimmer 2.4s linear infinite`,
    new: 'background: linear-gradient(90deg, #16224a, #22356f 55%, #3b3f78 80%, #c98a7a)',
  };
  const blocks = [
    { k: 'y', name: "Yesterday's set", pos: pc(0, arrive), bg: BG.old },
    ...(wait ? [{ k: 'w', name: quick ? 'Quick colour version' : "Yesterday's set, still up", pos: pc(arrive, start), bg: quick ? BG.quick : BG.old, dark: quick }] : []),
    { k: 'a', name: basic ? '' : 'AI', pos: pc(start, end), bg: BG.ai },
    { k: 'n', name: T(`Today's set · ready ${clock(end)}`), pos: pc(end, span), bg: BG.new },
  ];
  const srcWord = cfg.source === 'bing' ? 'New Bing image' : 'New picture';
  const marks = [
    { t: T('22:00'), s: at(0) },
    { t: T(`${srcWord} ~00:00`), s: at(arrive) },
    ...(wait ? [{ t: T(`AI starts ${clock(start)}`), s: at(start) }] : []),
  ];
  const story = T(basic
    ? `When the new picture arrives around midnight, colour-graded versions are ready within seconds.`
    : quick
      ? (wait ? `When the new picture arrives around midnight, you get quick colour-graded versions of it within seconds. At ${clock(start)} the AI starts, and each wallpaper is upgraded as soon as it's done (all by about ${clock(end)}).`
        : `When the new picture arrives, you get quick colour-graded versions of it within seconds while the AI works. Each wallpaper is upgraded as soon as it's done (all by about ${clock(end)}).`)
      : (wait ? `Yesterday's Midnight wallpaper stays up after midnight, so nothing changes suddenly. At ${clock(start)} the AI starts, and each new wallpaper replaces yesterday's as soon as it's done (all by about ${clock(end)}).`
        : `Yesterday's wallpapers stay up while the AI works, so nothing changes suddenly. Each new wallpaper replaces yesterday's as soon as it's done (all by about ${clock(end)}).`));

  // ---- location ----
  const lookup = async () => {
    const z = zip.trim();
    if (!z) return;
    setZipMsg('Looking up…');
    try {
      const pl = await invoke('lookup_zip', { zip: z, country: cfg.country || 'US' });
      setCfg({ zipcode: z, latitude: pl.latitude, longitude: pl.longitude, place_name: pl.name });
      setZipMsg('');
    } catch (e) { setZipMsg(`Couldn't find that code (${String(e).split('\n')[0].slice(0, 80)})`); }
  };
  const sr = snap.sun_raw;
  const sunText = cfg.latitude != null
    ? T(`${cfg.place_name || 'Your location'} · sunrise ${hhmm(sr[1])} · sunset ${hhmm(sr[8])}`)
    : 'Enter your ZIP or postal code so the times follow your sunrise and sunset.';

  const days = cfg.keep_days || 7;
  const setDays = (nn) => setCfg({ keep_days: Math.max(1, Math.min(365, nn)) });
  const commitDays = () => { const v = daysRef.current; if (v == null) return; setDaysDraft(null); const nn = parseInt(v, 10); if (!isNaN(nn)) setDays(nn); };
  const stepDays = (d) => { commitDays(); setCfg((c) => ({ keep_days: Math.max(1, Math.min(365, (c.keep_days || 7) + d)) })); };
  const inputS = 'padding: 8px 10px; border-radius: 8px; border: 1px solid var(--inputB); background: var(--input); color: var(--fg); font: 400 13px Inter, sans-serif';
  const btnS = 'padding: 8px 14px; min-height: 36px; border-radius: 8px; border: 1px solid var(--inputB); background: var(--input); color: var(--fg); font: 500 13px Inter, sans-serif; cursor: pointer';
  const smallBtn = btnS + '; min-height: 30px; padding: 5px 10px; font-size: 12px';
  const card = 'padding: 18px 20px; border-radius: 16px; background: var(--card); border: 1px solid var(--cardB); backdrop-filter: blur(14px); box-shadow: 0 6px 20px rgba(0,0,0,0.1); display: flex; flex-direction: column; gap: 12px';
  const check = `width: 18px; height: 18px; margin: 0; flex: none; accent-color: ${a.acc}`;
  const osName = snap.os === 'windows' ? 'Windows' : snap.os === 'macos' ? 'macOS' : 'Linux';

  return html`
  <div style="position: absolute; inset: 0; overflow: hidden; background: #0b0d12; color: #f1f3f8; font-family: Inter, system-ui, sans-serif">
  <div style="position: absolute; inset: 0; color: var(--fg); transition: background 0.8s; ${vars}; background: linear-gradient(165deg, ${s[0]} 0%, ${s[1]} 55%, ${s[2]} 100%)">
  <${DragStrip} h=${22} />
  <div class="scroller" style="position: absolute; top: 22px; left: 0; right: 0; bottom: 0; padding: 4px 32px 30px 40px; display: flex; flex-direction: column; gap: 20px; overflow-y: auto; overflow-x: hidden">
    <header style="display: flex; align-items: center; gap: 18px; position: relative; z-index: 7">
      <a href="#" onClick=${(e) => { e.preventDefault(); setPage('overview'); }} style="display: flex; align-items: center; gap: 6px; font-size: 14px; text-decoration: none; color: var(--link)"><${Icon} d="M15 5l-7 7 7 7" size="16" sw="2.2" />Overview</a>
      <h1 style="margin: 0; font-size: 26px">Settings</h1>
    </header>
    <section aria-label="When new wallpapers are made" style="display: flex; flex-direction: column; gap: 14px">
      <div style="display: flex; gap: 28px; align-items: flex-end; flex-wrap: wrap">
        <div style="display: flex; flex-direction: column; gap: 6px">
          <div style="font-size: 13px; color: var(--fg2)">Make new wallpapers</div>
          <div style="display: flex; gap: 10px; align-items: center">
            <div role="radiogroup" aria-label="When to make them" style="display: inline-flex; padding: 3px; border-radius: 10px; background: var(--input); border: 1px solid var(--inputB)">
              <button role="radio" aria-checked=${runMode === 'asap'} onClick=${() => setCfg({ run_mode: 'asap' })} class="sq" style="padding: 7px 14px; min-height: 34px; border: 0; border-radius: 8px; font: 600 13px Inter, sans-serif; cursor: pointer; ${seg(runMode === 'asap')}">${cfg.source === 'bing' ? 'When Bing posts' : 'When the picture is posted'}</button>
              <button role="radio" aria-checked=${runMode === 'time'} onClick=${() => setCfg({ run_mode: 'time' })} class="sq" style="padding: 7px 14px; min-height: 34px; border: 0; border-radius: 8px; font: 600 13px Inter, sans-serif; cursor: pointer; ${seg(runMode === 'time')}">At a set time</button>
            </div>
            ${runMode === 'time' ? html`<label style="position: absolute; width: 1px; height: 1px; overflow: hidden" for="runat">Start time</label><input id="runat" value=${runAtText ?? T(cfg.run_at)} onInput=${(e) => setRunAtText(e.target.value)} onChange=${(e) => { const m = parseTime(e.target.value); if (m != null) setCfg({ run_at: hhmm(m) }); setRunAtText(null); }} inputmode="numeric" style="${inputS}; width: ${c12 ? 90 : 64}px; font-weight: 700; font-size: 15px; text-align: center" />` : null}
          </div>
        </div>
        ${basic
          ? html`<div style="font-size: 13px; color: var(--fg2); max-width: 300px">Colour grading takes seconds, so there's nothing to wait for.</div>`
          : html`<div style="display: flex; flex-direction: column; gap: 6px">
          <div style="font-size: 13px; color: var(--fg2)">Until they're ready, show</div>
          <div role="radiogroup" aria-label="What to show until they are ready" style="display: inline-flex; padding: 3px; border-radius: 10px; background: var(--input); border: 1px solid var(--inputB)">
            <button role="radio" aria-checked=${!quick} onClick=${() => setCfg({ interim: 'keep' })} class="sq" style="padding: 7px 14px; min-height: 34px; border: 0; border-radius: 8px; font: 600 13px Inter, sans-serif; cursor: pointer; ${seg(!quick)}">Yesterday's set</button>
            <button role="radio" aria-checked=${quick} onClick=${() => setCfg({ interim: 'quick' })} class="sq" style="padding: 7px 14px; min-height: 34px; border: 0; border-radius: 8px; font: 600 13px Inter, sans-serif; cursor: pointer; ${seg(quick)}">A quick colour version</button>
          </div>
        </div>`}
      </div>
      <div style="position: relative; height: 60px; border-radius: 16px; overflow: hidden; background: rgba(255,255,255,0.08); backdrop-filter: blur(16px) saturate(1.3); border: 1px solid rgba(255,255,255,0.32); box-shadow: 0 12px 28px rgba(0,0,0,0.24), 0 2px 6px rgba(0,0,0,0.16)">
        ${blocks.map((bl) => html`<div key=${bl.k} style="position: absolute; top: 0; bottom: 0; display: flex; align-items: center; justify-content: center; overflow: hidden; font-size: 13px; font-weight: 600; text-shadow: 0 1px 2px rgba(0,0,0,0.5); white-space: nowrap; border-right: 1px solid rgba(255,255,255,0.4); transition: left 0.5s cubic-bezier(.3,.7,.2,1), width 0.5s cubic-bezier(.3,.7,.2,1); ${bl.bg}; ${bl.dark ? 'color:#132033;text-shadow:none' : 'color:#ffffff'}; ${bl.pos}">${bl.name}</div>`)}
        <div style="position: absolute; inset: 0; pointer-events: none; border-radius: 16px; background: linear-gradient(180deg, rgba(255,255,255,0.24) 0%, rgba(255,255,255,0.07) 46%, rgba(255,255,255,0) 56%, rgba(255,255,255,0.04) 100%); box-shadow: inset 0 1px 0 rgba(255,255,255,0.55)"></div>
      </div>
      <div style="position: relative; height: 18px; margin-top: -8px">
        ${marks.map((m, i) => html`<div key=${i} style="position: absolute; top: 2px; font-size: 12px; color: var(--fg); white-space: nowrap; border-left: 1px solid var(--fg2); padding-left: 5px; transition: left 0.5s cubic-bezier(.3,.7,.2,1); ${m.s}">${m.t}</div>`)}
      </div>
      <p style="margin: 0; font-size: 14px; line-height: 1.45; color: var(--fg)">${story}</p>
    </section>
    <div style="display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); gap: 18px; align-items: start; margin-top: 4px">
      <div style="display: flex; flex-direction: column; gap: 18px">
      <section style=${card}>
        <h2 style="margin: 0; font-size: 15px; font-weight: 700">AI model</h2>
        <div style="font-size: 12px; color: var(--fg2)">${gpuLine}</div>
        <div style="display: flex; flex-direction: column; gap: 2px">
          ${models.map((m) => html`<div key=${m.key} style="display: flex; align-items: center; gap: 10px; padding: 2px 6px; border-radius: 10px; ${m.isUse ? 'background: var(--input); box-shadow: inset 0 0 0 1px var(--inputB), 0 4px 14px rgba(0,0,0,0.1)' : ''}">
              <button onClick=${m.use} style="flex: 1; min-width: 0; display: flex; align-items: center; gap: 12px; text-align: left; padding: 7px 8px; border: 0; background: transparent; color: var(--fg); cursor: pointer; font-family: inherit">
                <div style="flex: 1; min-width: 0"><div style="font-size: 14px; font-weight: 600">${m.name} <span style="font-weight: 400; color: var(--fg2)">${m.sub}</span></div>
                  ${m.downloading
                    ? html`<div style="font-size: 12px; color: var(--fg)">${m.dlText}</div><div style="margin-top: 5px; height: 6px; border-radius: 3px; background: var(--line); overflow: hidden"><div style="height: 100%; border-radius: 3px; background: linear-gradient(90deg, ${a.acc}, ${a.ring}); box-shadow: 0 0 8px ${a.glow}; transition: width 0.4s linear; ${m.dlBar}"></div></div>`
                    : html`<div style="font-size: 12px; color: var(--fg2)">${m.status}${hw && hw.vram && m.vram && m.vram > hw.vram + 0.5 ? ` · more than your ${Math.round(hw.vram)} GB card has: slow` : ''}</div>`}
                </div>
                <span style="font-size: 12px; padding: 3px 8px; border-radius: 6px; background: var(--input); border: 1px solid var(--line); white-space: nowrap">${m.vramText}</span>
                <div style="width: 96px; font-size: 12px; color: var(--fg2)">${m.qText}</div>
              </button>
              <div style="min-width: 84px; display: flex; gap: 6px; justify-content: flex-end">
                ${m.canRemake ? html`<button onClick=${m.remake} aria-label=${`Remake today's set with ${m.name}`} title=${`Remake today's set with ${m.name} (other models' pictures stay)`} style="${smallBtn}; display: inline-flex; align-items: center; justify-content: center; width: 32px; padding: 0"><${Icon} d="M21 12a9 9 0 1 1-3-6.7L21 8M21 3v5h-5" size="14" sw="2.4" /></button>` : null}
                ${m.canRemove ? html`<button onClick=${m.remove} style=${smallBtn}>Uninstall</button>` : null}
                ${m.downloading ? html`<button onClick=${m.cancel} style=${smallBtn}>Cancel</button>` : null}
                ${m.canInstall ? html`<button onClick=${m.install} style=${smallBtn}>Install</button>` : null}
                ${m.isUse && m.installed ? html`<span style="display: inline-flex; align-items: center; gap: 5px; padding: 4px 10px; border-radius: 999px; background: ${a.acc}; color: ${a.text}; border: 1px solid ${a.ring}; font-size: 12px; font-weight: 700; white-space: nowrap; box-shadow: 0 2px 8px rgba(0,0,0,0.18)"><${Icon} d="M5 12l5 5 9-10" size="12" sw="3" />In use</span>` : null}
              </div>
            </div>`)}
        </div>
        ${S.install_error ? html`<div style="font-size: 12px; color: ${light ? '#a3262e' : '#ff9d96'}">Download problem: ${S.install_error}</div>` : null}
      </section>
      <section style="${card}; backdrop-filter: blur(20px) saturate(1.3); box-shadow: 0 10px 30px rgba(0,0,0,0.12)">
        <h2 style="margin: 0; font-size: 15px; font-weight: 700">Where the daily picture comes from</h2>
        <div role="radiogroup" aria-label="Daily picture source" style="display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px">
          ${SOURCES.map((o) => html`<button key=${o.id} role="radio" aria-checked=${cfg.source === o.id} onClick=${() => setCfg({ source: o.id })} class="sq" style="text-align: left; padding: 12px 14px; border-radius: 12px; border: 1px solid; color: var(--fg); cursor: pointer; font: 400 13px Inter, sans-serif; ${cfg.source === o.id ? 'border-color: var(--inputB); background: var(--input); box-shadow: 0 4px 14px rgba(0,0,0,0.1)' : 'border-color: var(--line); background: transparent'}"><strong style="font-size: 14px">${o.name}</strong><br /><span style="font-size: 12px; color: var(--fg2)">${o.sub}</span></button>`)}
        </div>
        ${cfg.source === 'custom' ? html`
          <div style="display: flex; gap: 8px; align-items: center"><label for="cust" style="font-size: 13px; white-space: nowrap">Address or folder</label><input id="cust" value=${custDraft ?? cfg.custom_source} onInput=${(e) => setCustDraft(e.target.value)} onBlur=${commitCust} onKeyDown=${(e) => { if (e.key === 'Enter') { e.preventDefault(); commitCust(); } }} placeholder=${snap.os === 'windows' ? 'https://example.com/daily.json  or  D:\\Pictures\\Daily' : 'https://example.com/daily.json  or  ~/Pictures/Daily'} style="${inputS}; flex: 1; min-width: 0" /><button onClick=${async () => { const f = await invoke('pick_folder', { start: custRef.current ?? cfg.custom_source }); if (f) { setCustDraft(null); setCfg({ custom_source: f }); } }} style=${btnS}>Browse…</button><button onClick=${async () => { commitCust(); setTestMsg('Testing…'); await pendingSave.flush(); setTestMsg(await invoke('test_source')); }} style=${btnS}>Test it</button></div>
          <div style="font-size: 12px; color: var(--fg2)">${testMsg || 'Works with a direct link to a picture that changes daily, an RSS or JSON feed, or a folder (a different picture is picked each day).'}</div>` : null}
        <label style="display: flex; gap: 10px; align-items: center; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.source_fallback} onChange=${(e) => setCfg({ source_fallback: e.target.checked })} style=${check} />If it has nothing new today, use the next source in this list</label>
      </section>
      </div>
      <div style="display: flex; flex-direction: column; gap: 18px">
        <section style=${card}>
          <h2 style="margin: 0; font-size: 15px; font-weight: 700">Saved wallpapers</h2>
          <div style="display: flex; gap: 8px"><label style="position: absolute; width: 1px; height: 1px; overflow: hidden" for="fld">Folder</label><input id="fld" readonly value=${snap.images_dir} title="Double-click to open" onDblClick=${() => invoke('open_folder', { path: '' })} style="${inputS}; flex: 1; min-width: 0" /><button onClick=${async () => { const f = await invoke('pick_folder', { start: snap.images_dir }); if (f) setCfg({ images_folder: f }); }} style=${btnS}>Browse…</button></div>
          <div style="display: flex; align-items: center; gap: 10px; font-size: 14px">
            <label for="days">Keep for</label>
            <div style="display: flex; align-items: stretch; border-radius: 8px; overflow: hidden; border: 1px solid var(--inputB)">
              <input id="days" type="text" inputmode="numeric" value=${daysDraft ?? days} onInput=${(e) => setDaysDraft(e.target.value)} onBlur=${commitDays} onKeyDown=${(e) => { if (e.key === 'Enter') { e.preventDefault(); commitDays(); } if (e.key === 'ArrowUp') { e.preventDefault(); stepDays(1); } if (e.key === 'ArrowDown') { e.preventDefault(); stepDays(-1); } }} style="width: 44px; padding: 7px 8px; border: 0; background: var(--input); color: var(--fg); font: 700 14px Inter, sans-serif; text-align: right" />
              <div style="display: flex; flex-direction: column; gap: 1px; background: var(--inputB)"><button aria-label="One more day" onClick=${() => stepDays(1)} style="width: 26px; height: 17px; padding: 0; border: 0; background: var(--input); color: var(--fg); cursor: pointer; font-size: 9px">▲</button><button aria-label="One less day" onClick=${() => stepDays(-1)} style="width: 26px; height: 17px; padding: 0; border: 0; background: var(--input); color: var(--fg); cursor: pointer; font-size: 9px">▼</button></div>
            </div>
            <span>${days === 1 ? 'day' : 'days'}</span><span style="font-size: 12px; color: var(--fg2)">About ${Math.round(days * liveCount * 0.9)} MB</span>
          </div>
          <label style="display: flex; gap: 10px; align-items: center; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.auto_delete} onChange=${(e) => setCfg({ auto_delete: e.target.checked })} style=${check} />Delete older ones automatically</label>
        </section>
        <section style=${card}>
          <h2 style="margin: 0; font-size: 15px; font-weight: 700">Desktop & ${osName}</h2>
          <div style="display: flex; gap: 18px; align-items: center; flex-wrap: wrap; font-size: 14px">
            <span style="display: flex; gap: 8px; align-items: center">Clock <span role="radiogroup" aria-label="Clock" style="display: inline-flex; padding: 3px; border-radius: 10px; background: var(--input); border: 1px solid var(--inputB)"><button role="radio" aria-checked=${!c12} onClick=${() => setCfg({ clock_12h: false })} class="sq" style="padding: 5px 12px; min-height: 30px; border: 0; border-radius: 7px; font: 600 12px Inter, sans-serif; cursor: pointer; ${seg(!c12)}">24-hour</button><button role="radio" aria-checked=${c12} onClick=${() => setCfg({ clock_12h: true })} class="sq" style="padding: 5px 12px; min-height: 30px; border: 0; border-radius: 7px; font: 600 12px Inter, sans-serif; cursor: pointer; ${seg(c12)}">12-hour</button></span></span>
            <label style="display: flex; gap: 8px; align-items: center">Picture fit <select class="sel" onChange=${(e) => setCfg({ fit: e.target.value })} style=${inputS}>${FITS.map(([v, l]) => html`<option value=${v} selected=${v === cfg.fit}>${l}</option>`)}</select></label>
          </div>
          <label style="display: flex; gap: 10px; align-items: flex-start; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.lock_screen || cfg.lock_screen_only} disabled=${cfg.lock_screen_only} onChange=${(e) => setCfg({ lock_screen: e.target.checked })} style="${check}; margin-top: 1px" /><span>Use the same wallpaper on the lock screen<br /><span style="font-size: 12px; color: var(--fg2)">It changes with the time of day too</span></span></label>
          <label style="display: flex; gap: 10px; align-items: flex-start; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.lock_screen_only} onChange=${(e) => setCfg({ lock_screen_only: e.target.checked })} style="${check}; margin-top: 1px" /><span>Only change the lock screen<br /><span style="font-size: 12px; color: var(--fg2)">Leaves your desktop wallpaper alone, for Wallpaper Engine or a wallpaper you already love</span></span></label>
          <label style="display: flex; gap: 10px; align-items: center; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.run_at_startup} onChange=${(e) => setCfg({ run_at_startup: e.target.checked })} style=${check} />Start with ${osName}</label>
          <label style="display: flex; gap: 10px; align-items: center; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.plugged_in_only} onChange=${(e) => setCfg({ plugged_in_only: e.target.checked })} style=${check} />Only run the AI while plugged in</label>
        </section>
        <${Updates} snap=${snap} cfg=${cfg} setCfg=${setCfg} card=${card} btnS=${btnS} check=${check} a=${a} />
        <section style=${card}>
          <h2 style="margin: 0; font-size: 15px; font-weight: 700">Location</h2>
          <div style="font-size: 12px; color: var(--fg2); margin-top: -6px">Used to work out sunrise and sunset. To move or skip a time of day, use edit mode on the overview.</div>
          <div style="display: flex; gap: 12px; align-items: center; flex-wrap: wrap"><label style="position: absolute; width: 1px; height: 1px; overflow: hidden" for="ctry">Country</label><select class="sel" id="ctry" onChange=${(e) => setCfg({ country: e.target.value })} style=${inputS}>${COUNTRIES.map(([v, l]) => html`<option value=${v} selected=${v === cfg.country}>${l}</option>`)}</select><label style="position: absolute; width: 1px; height: 1px; overflow: hidden" for="zip">ZIP or postal code</label><input id="zip" value=${zip} placeholder="ZIP code" onInput=${(e) => setZip(e.target.value)} onKeyDown=${(e) => { if (e.key === 'Enter') lookup(); }} onBlur=${() => { if (zip.trim() && zip.trim() !== cfg.zipcode) lookup(); }} style="${inputS}; width: 90px" /><span style="font-size: 13px; color: var(--fg2)">${zipMsg || sunText}</span></div>
        </section>
      </div>
    </div>
    <div style="font-size: 11px; line-height: 1.5; color: var(--fg2); text-align: right">Bing Dynamic Desktop ${snap.version}<br />© 2026 Ziobro Industries Corp. All rights reserved.</div>
  </div>
  <${WindowButtons} fg="var(--fg)" />
  </div>
  </div>`;
}

// Check for updates: looks at the app's GitHub releases, downloads a newer version, installs
// it and restarts into it.
function Updates({ snap, cfg, setCfg, card, btnS, check, a }) {
  const u = snap.update || {};
  const stage = u.stage || '';
  const busy = ['checking', 'downloading', 'installing', 'restarting'].includes(stage);
  // The background app has already downloaded a new version and installs it once the window
  // is closed; the button installs it right away instead.
  const ready = (stage === '' || stage === 'current') && snap.status?.update_ready ? snap.status.update_ready : '';
  const line = ready ? `Version ${ready} is downloaded. It installs when you close this window.` : {
    '': `You have version ${snap.version}.`,
    checking: 'Checking GitHub for a new version…',
    current: `You're up to date (version ${snap.version}).`,
    downloading: `Downloading version ${u.version}${u.text ? ` · ${u.text}` : ''}`,
    installing: `Installing version ${u.version}…`,
    restarting: `Restarting into version ${u.version}…`,
    error: u.text || 'Something went wrong.',
  }[stage] ?? '';
  return html`<section style=${card}>
    <h2 style="margin: 0; font-size: 15px; font-weight: 700">Updates</h2>
    <div style="display: flex; gap: 12px; align-items: center">
      <div style="flex: 1; min-width: 0">
        <div style="font-size: 13px; color: ${stage === 'error' ? 'var(--fg)' : 'var(--fg2)'}">${line}${stage === 'downloading' && u.url ? html` · <a href="#" onClick=${(e) => { e.preventDefault(); invoke('open_url', { url: u.url }); }} style="color: var(--link)">what's new</a>` : null}</div>
        ${stage === 'downloading' || stage === 'installing' ? html`<div style="margin-top: 6px; height: 6px; border-radius: 3px; background: var(--line); overflow: hidden"><div style="height: 100%; border-radius: 3px; background: linear-gradient(90deg, ${a.acc}, ${a.ring}); box-shadow: 0 0 8px ${a.glow}; transition: width 0.4s linear; width: ${Math.round((u.progress || 0) * 100)}%"></div></div>` : null}
      </div>
      ${stage === 'downloading'
        ? html`<button onClick=${() => invoke('update_cancel')} style=${btnS}>Cancel</button>`
        : html`<button disabled=${busy} onClick=${() => invoke('update_start')} style="${btnS}; white-space: nowrap; ${busy ? 'opacity: 0.6; cursor: default' : ''}">${ready ? 'Restart and update now' : 'Check for updates'}</button>`}
    </div>
    <label style="display: flex; gap: 10px; align-items: center; font-size: 14px; cursor: pointer"><input type="checkbox" checked=${cfg.auto_update} onChange=${(e) => setCfg({ auto_update: e.target.checked })} style=${check} />Install updates automatically</label>
  </section>`;
}

// This is an app window, not a web page: no browser right-click menu
// (Back, Refresh, Save as, Print...) and no browser shortcuts. Text boxes
// keep their menu so copy and paste still work.
const isText = (t) => t && (t.tagName === 'INPUT' && !['checkbox', 'radio', 'range', 'button'].includes(t.type) || t.tagName === 'TEXTAREA' || t.isContentEditable);
document.addEventListener('contextmenu', (e) => { if (!isText(e.target)) e.preventDefault(); });
window.addEventListener('keydown', (e) => {
  const k = e.key.toLowerCase();
  const ctrl = e.ctrlKey || e.metaKey;
  if (k === 'f5' || k === 'f7' || k === 'browserback' || k === 'browserforward' || k === 'browserrefresh'
    || (ctrl && ['r', 'p', 's', 'f', 'g', 'u', 'j', 'o', 'n', 't', 'h', '=', '+', '-', '0'].includes(k))
    || (ctrl && e.shiftKey && ['i', 'c', 'r'].includes(k))
    || (e.altKey && (k === 'arrowleft' || k === 'arrowright'))) e.preventDefault();
}, true);
// Zooming the page with Ctrl+wheel would break the fixed layout.
window.addEventListener('wheel', (e) => { if (e.ctrlKey) e.preventDefault(); }, { passive: false });
render(html`<${App} />`, document.getElementById('app'));
