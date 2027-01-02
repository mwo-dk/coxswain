import { invoke, convertFileSrc } from "@tauri-apps/api/core";

import { t, num, i18n } from "./i18n.svelte.js";

export { invoke, convertFileSrc };

const NAMED = {
  Enter: "Enter",
  Escape: "Esc",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  " ": "Space",
  ContextMenu: "Menu",
};

// With Alt/Ctrl held, `key` can be a composed character (macOS Option), so use the
// physical key for these.
const CODES = { Period: ".", Comma: ",", Minus: "-", Equal: "=", Slash: "/", Semicolon: ";", Space: "Space" };

/** A key pressed while an input method (Japanese, Korean, Chinese …) is still composing: it
 *  belongs to the composition, not to Coxswain. WebKit marks some of them only by keyCode 229. */
export const composing = (e) => e.isComposing || e.keyCode === 229;

/** A key written as on the keyboard, for the eye: Ctrl+G, not the keymap's Ctrl+g. */
export const keyShown = (k) => k.replace(/\+([a-z])$/, (_, c) => "+" + c.toUpperCase());

/** The canonical key string, exactly as coxswain-core's `Key` displays it; "" while composing. */
export function keyString(e) {
  if (composing(e)) return "";
  let k = e.key;
  let shift = e.shiftKey;
  if (/^F\d{1,2}$/.test(k)) {
    // function key
  } else if (NAMED[k]) {
    k = NAMED[k];
  } else {
    if (e.altKey || e.ctrlKey) {
      if (/^Key[A-Z]$/.test(e.code)) k = e.code.slice(3).toLowerCase();
      else if (/^Digit\d$/.test(e.code)) k = e.code.slice(5);
      else if (CODES[e.code] && !shift) k = CODES[e.code];
    }
    if (k === "Space") {
      // Ctrl+Space
    } else if ([...k].length !== 1) {
      return null; // a lone modifier, dead key, ...
    } else if (/[a-z]/i.test(k)) {
      shift = shift || k !== k.toLowerCase();
      k = shift ? k.toUpperCase() : k.toLowerCase();
    } else {
      shift = false; // punctuation already says whether Shift was held
    }
  }
  return (e.ctrlKey ? "Ctrl+" : "") + (e.altKey ? "Alt+" : "") + (shift ? "Shift+" : "") + k;
}

/** The editor or Compare in `modal` or under it (F1 → Features over one): the window that may
 *  hold unsaved text when the app is closed. */
export function textWindowIn(modal) {
  for (let m = modal; m; m = m.back) if (m.kind === "editor" || m.kind === "compare") return m;
  return null;
}

/** Whether `path` is `folder` or below it; `folder` may end with `sep` (a root). */
export const inside = (path, folder, sep) => path === folder || path.startsWith(folder.endsWith(sep) ? folder : folder + sep);
/** Whether `p` is one of the marks `m` (a Set) or inside a marked folder (a folder takes the
 *  files of other groups along). Each of `p`'s folders is looked up, so the cost does not grow
 *  with the marks; on Windows a folder written with `/` counts too. */
export const taken = (p, m, sep) => {
  if (m.has(p)) return true;
  const seps = sep === "\\" ? "\\/" : sep;
  for (let i = 0; i < p.length; i++) if (seps.includes(p[i]) && (m.has(p.slice(0, i)) || m.has(p.slice(0, i + 1)))) return true;
  return false;
};
/** Whether every group of Find duplicates still keeps a copy with `marks` gone: one that is not
 *  marked and not inside a marked folder, so a tick costs the same with 50,000 groups marked. */
export const keepsOne = (groups, marks, sep) => {
  const m = new Set(marks);
  return groups.every((g) => g.items.some((it) => !taken(it.path, m, sep)));
};
/** `list` without its entry at `i`: one of two equal entries (config.toml may name one twice) goes, not both. */
export const without = (list, i) => list.filter((_, j) => j !== i);
/** Which of pane `p`'s saved tabs shows at a start in `dir`: the one that has it when it was
 *  `named` on the command line, the one shown last when it is only where the app was started; a
 *  new one, after the last, when none has it. */
export const startTab = (p, dir, named) => {
  const i = p.tabs[p.active]?.dir === dir ? p.active : p.tabs.findIndex((t) => t.dir === dir);
  return i < 0 ? p.tabs.length : named ? i : p.active;
};
/** The folders to watch: each tab's own, the columns view's other columns, `extra(t)` (a
 *  repository's), then `more`; each once. */
export const watchList = (tabs, extra, more) => [...new Set([...tabs.flatMap((t) => [t.dir, ...t.columns, ...extra(t)]), ...more].filter(Boolean))];
/** Whether a name from the backend is no text, or a path goes through one (`names.rs`): it is
 *  shown, and every command on it is refused. A preview's row has its number for a path. */
export const isOdd = (p) => typeof p === "string" && p.includes("\0");
/** The most pixels a scrolling box is made: WebKit lays out up to about 2^25. */
const MOST_PIXELS = 2 ** 24;
/** The box a list `full` pixels high scrolls in, seen through `height`: how high it is made
 *  (`box`), and how many of the list's pixels one of its own stands for (`scale`, 1 while all fit). */
export const scrollBox = (full, height) => {
  const box = Math.min(full, MOST_PIXELS);
  return { box, scale: box > height ? Math.max(1, (full - height) / (box - height)) : 1 };
};
/** Asks that may overlap: `ask(promise, ok, bad)` hands on the newest one's answer alone, whatever
 *  order they come in. */
export const newestOnly = () => {
  let asks = 0;
  return (promise, ok, bad) => {
    const ask = ++asks;
    return promise.then((v) => ask === asks && ok(v), (e) => ask === asks && bad(e));
  };
};
export const basename = (p) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;
export const parent = (p) => {
  const sep = p.includes("\\") && !p.includes("/") ? "\\" : "/";
  const i = p.replace(/[\\/]+$/, "").lastIndexOf(sep);
  if (i < 0) return null;
  return i === 0 ? sep : p.slice(0, i) + (/^[A-Za-z]:$/.test(p.slice(0, i)) ? sep : "");
};

/** Breadcrumb segments: [{ name, path }], root first. */
export function crumbs(p, home) {
  const out = [];
  let cur = p;
  while (cur) {
    out.unshift({ name: cur === home ? "~" : basename(cur) || cur, path: cur });
    if (cur === home) break;
    cur = parent(cur);
  }
  return out;
}

// Left-to-right isolate: keeps "338 B" and dates in order inside right-to-left (Hebrew) text.
const ltr = (s) => `\u2066${s}\u2069`;

/** Exact bytes below 10 KB, then one decimal. */
export function size(n) {
  const fmt = (v, digits, u) => ltr(`${sizeNum(v, digits)} ${t(`unit.${u}`)}`);
  if (n < 10_240) return fmt(n, 0, "B");
  let v = n;
  for (const u of ["KB", "MB", "GB", "TB", "PB"]) {
    v /= 1024;
    if (v < 1024) return fmt(v, v < 100 ? 1 : 0, u);
  }
  return fmt(v, 0, "EB");
}

// A size's number with no or one decimal: a row's size is drawn often, so the two formatters
// are made once per language.
let sz = { lang: "", f: [] };
function sizeNum(v, digits) {
  if (sz.lang !== i18n.lang) sz = { lang: i18n.lang, f: [0, 1].map((k) => new Intl.NumberFormat(i18n.lang, { minimumFractionDigits: k, maximumFractionDigits: k, useGrouping: false })) };
  return sz.f[digits].format(v);
}

// Two digits at least, in the language's own (Persian writes ۰۵); one formatter per language.
let two = { lang: "", f: null };
function pad2(n) {
  if (two.lang !== i18n.lang) two = { lang: i18n.lang, f: new Intl.NumberFormat(i18n.lang, { minimumIntegerDigits: 2, useGrouping: false }) };
  return two.f.format(n);
}

const ymd = (d) => `${pad2(d.getFullYear())}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;

export function date(secs) {
  if (!secs) return "";
  const d = new Date(secs * 1000);
  return ltr(`${ymd(d)} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`);
}

/** The day alone, in the language's own digits. */
export function day(secs) {
  return secs ? ltr(ymd(new Date(secs * 1000))) : "";
}

const H = 3600;
const D = 24 * H;

/** Short relative age, as on the age chip: 5m, 3h, 2d, 4w, 8mo, 2y. */
export function age(secs) {
  if (!secs) return "";
  const s = Math.max(0, Date.now() / 1000 - secs);
  const a = (key, n) => t(`age.${key}`, { n: num(n) });
  if (s < H) return a("minutes", Math.max(1, Math.round(s / 60)));
  if (s < D) return a("hours", Math.round(s / H));
  if (s < 14 * D) return a("days", Math.round(s / D));
  if (s < 60 * D) return a("weeks", Math.round(s / (7 * D)));
  if (s < 365 * D) return a("months", Math.round(s / (30 * D)));
  return a("years", Math.round(s / (365 * D)));
}

const rgb = (c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));
const lin = (v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
/** WCAG relative luminance of a `#rrggbb`. */
const lum = (c) => {
  const [r, g, b] = rgb(c).map(lin);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
/** WCAG contrast ratio of two `#rrggbb` colours, 1 to 21. */
export const contrast = (a, b) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};
const mix = (a, b, f) => "#" + rgb(a).map((v, i) => Math.round(v * (1 - f) + rgb(b)[i] * f).toString(16).padStart(2, "0")).join("");
const isHex = (c) => /^#[0-9a-f]{6}$/i.test(c ?? "");

/**
 * The age chip's colours: the theme's accent when new (its `age_new` slot, if set), fading
 * with age (a log scale: an hour or less is new, a year or more is old) to `age_old`, by
 * default the accent at 30 % over the panel. The letters are black or white, whichever reads
 * better on that colour (at least 4.5 : 1 on every chip). An accent that is the panel's own
 * colour (the file managers' blue) gives its text colour instead. `""` when there is no date
 * or the theme gives no colours.
 */
export function ageStyle(secs, theme) {
  if (!secs || !theme) return "";
  const panel = isHex(theme.panel?.bg) ? theme.panel.bg : "#000000";
  const pick = (...cs) => cs.find(isHex);
  let fresh = pick(theme.age_new?.bg, theme.accent?.bg, theme.accent?.fg, theme.panel?.fg);
  if (!fresh) return "";
  if (!theme.age_new?.bg && contrast(fresh, panel) < 1.5) fresh = pick(theme.accent?.fg, theme.panel?.fg) ?? fresh;
  const old = pick(theme.age_old?.bg) ?? mix(fresh, panel, 0.7);
  const s = Math.max(1, Date.now() / 1000 - secs);
  const f = Math.min(1, Math.max(0, Math.log(s / H) / Math.log((365 * D) / H)));
  const bg = mix(fresh, old, f);
  return `background:${bg};color:${contrast(bg, "#000000") >= contrast(bg, "#ffffff") ? "#000000" : "#ffffff"}`;
}

/** A red that reads on `bg` (4.5 : 1 or more): the boards' red, as far towards white or black,
 *  whichever reads better there, as it takes. */
export function alertFg(bg) {
  const far = contrast(bg, "#ffffff") >= contrast(bg, "#000000") ? "#ffffff" : "#000000";
  for (let f = 0; f < 1; f += 0.05) {
    const c = mix("#dc1e1e", far, f);
    if (contrast(c, bg) >= 4.5) return c;
  }
  return far;
}

/** Shell-quote a word the way coxswain-core's `quote` does: in double quotes for Windows'
 *  `cmd /C` (`win`), in single quotes for a Unix shell. */
export const quote = (s, win = false) =>
  /^[A-Za-z0-9_\-./+,:@]+$/.test(s) ? s : win ? `"${s.replaceAll('"', '""')}"` : `'${s.replaceAll("'", "'\\''")}'`;

/** Theme slots become CSS variables: --panel-fg, --panel-bg, ... */
export function applyTheme(theme, gui, look = "modern", crt = false) {
  // Shapes and chrome per look, and the tube (scanlines, glow) on top: looks.css.
  document.documentElement.dataset.look = look;
  document.documentElement.toggleAttribute("data-crt", crt);
  const root = document.documentElement.style;
  for (const [slot, s] of Object.entries(theme)) {
    const name = slot.replaceAll("_", "-");
    s.fg ? root.setProperty(`--${name}-fg`, s.fg) : root.removeProperty(`--${name}-fg`);
    s.bg ? root.setProperty(`--${name}-bg`, s.bg) : root.removeProperty(`--${name}-bg`);
    root.setProperty(`--${name}-weight`, s.bold ? "600" : "normal");
  }
  // Light or dark, for native controls and scrollbars.
  const bg = theme.panel?.bg ?? "#000000";
  const lum = parseInt(bg.slice(1, 3), 16) * 0.3 + parseInt(bg.slice(3, 5), 16) * 0.59 + parseInt(bg.slice(5, 7), 16) * 0.11;
  root.setProperty("color-scheme", lum > 128 ? "light" : "dark");
  // No slot is red in every theme, nor readable on its own panel.
  const panel = isHex(theme.panel?.bg) ? theme.panel.bg : "#000000";
  root.setProperty("--alert-fg", alertFg(isHex(theme.preview?.bg) ? theme.preview.bg : panel));
  root.setProperty("--cursor-alert-fg", alertFg(isHex(theme.cursor?.bg) ? theme.cursor.bg : panel));
  root.setProperty("--dialog-alert-fg", alertFg(isHex(theme.dialog?.bg) ? theme.dialog.bg : panel));
  root.setProperty("--font", gui.font);
  root.setProperty("--icon-font", [gui.icon_font, '"Coxswain Nerd Symbols"'].filter(Boolean).join(", "));
  root.setProperty("--mono-font", gui.mono_font);
  root.setProperty("--font-size", `${gui.font_size}px`);
  root.setProperty("--row", `${Math.round(gui.font_size * gui.line_height)}px`);
}

/** Tag colour ids (stored; never translated). Show them with tagName(). */
export const TAGS = ["red", "orange", "yellow", "green", "blue", "purple", "gray"];
export const tagName = (id) => t(`tag.${id}`);
export const TAG_COLORS = {
  red: "#ef5350",
  orange: "#ffa726",
  yellow: "#fdd835",
  green: "#66bb6a",
  blue: "#42a5f5",
  purple: "#ab47bc",
  gray: "#9e9e9e",
};

/** The old pictures the core reads and shows as a PNG it makes (`pictures::endings`): TIFF,
 *  TGA, Netpbm, DDS, HDR, OpenEXR, QOI, farbfeld, JPEG XL, IFF, PCX, XPM, XBM, Photoshop. Set
 *  once the config has come. */
const OLD = new Set();
export const setPictureEndings = (all) => (OLD.clear(), all.forEach((x) => OLD.add(x)));
export const isOldPicture = (name) => OLD.has(name.split(".").pop().toLowerCase());
/** What ffmpeg and ImageMagick show (`media::endings`): an ending's kind (`video_other`,
 *  `audio_other`, `heif`, `magick`, `raw`), and what each action takes. Set once the config
 *  has come. */
const MEDIA = new Map();
const MEDIA_TAKES = { media: new Set(), pictures: new Set() };
export function setMediaEndings(all) {
  MEDIA.clear();
  for (const kind of ["video_other", "audio_other", "heif", "magick", "raw"]) for (const x of all[kind] ?? []) MEDIA.set(x, kind);
  MEDIA_TAKES.media = new Set(["video", "video_other", "audio", "audio_other"].flatMap((k) => all[k] ?? []));
  MEDIA_TAKES.pictures = new Set(all.pictures ?? []);
}
const endingOfName = (name) => (name.includes(".") ? name.split(".").pop().toLowerCase() : "");
/** A video or a song *Convert video or audio* takes; a picture *Convert or edit pictures* takes. */
export const isMedia = (name) => MEDIA_TAKES.media.has(endingOfName(name));
export const isEditable = (name) => MEDIA_TAKES.pictures.has(endingOfName(name));
/** The media preview a kind gets its picture from (convert.rs `TOOLS`), for thumbnails. */
export const MEDIA_TOOL = { video: "ffmpeg", video_other: "ffmpeg", audio: "waveform", audio_other: "waveform", heif: "heif", magick: "imagemagick", raw: "raw", geo: "gdal", scad: "openscad", kicad: "kicad_thumb" };
/** Geodata (`geo::endings`): the vector endings, a map by GDAL (a GPX file's drawn without
 *  it); TIFF is geodata only when GDAL finds it is a GeoTIFF. Set once the config has come. */
const GEO = new Set();
export const setGeoEndings = (all) => (GEO.clear(), (all.vector ?? []).forEach((x) => GEO.add(x)));
/** A file *Convert geodata* may take: the backend leaves out a TIFF that is no GeoTIFF. */
export const isGeo = (name) => GEO.has(endingOfName(name)) || /\.tiff?$/i.test(name);
/** GeoJSON, KML and GPX are text: their preview shows the map or the source. */
export const isGeoText = (name) => /\.(geojson|kml|gpx)$/i.test(name);
/** An OpenSCAD model: *Export 3D model* takes it; its preview shows the model or the source. */
export const isScad = (name) => /\.scad$/i.test(name);
/** A KiCad schematic or board: *Export from KiCad* takes it. */
export const isKicad = (name) => /\.kicad_(sch|pcb)$/i.test(name);
/** A list of checksums, as `checksum::is_list` tells one. */
/** The first part of a split file, as `split::joins_into` tells one: `name.001`. */
export const isFirstPart = (name) => /.\.0*1$/.test(name) && /\.\d{3,}$/.test(name);
export const isSums = (name) => /^(SHA256SUMS|SHA512SUMS|B3SUMS)|\.(sha256|sha512|b3)$/i.test(name);
/** The endings whose preview a tool makes (`preview_tools::endings`), set once the config has
 *  come: *Preview with…* takes them. */
const PTOOL = new Set();
export const setPtoolEndings = (all) => (PTOOL.clear(), (all ?? []).forEach((x) => PTOOL.add(x)));
export const isPreviewed = (name) => PTOOL.has(endingOfName(name));

/** Every archive ending, longest first, and those of archives that take a password: the
 *  core's (`archive::endings`), set once the config has come (`setArchiveEndings`). */
const archive = { all: [], locked: [] };
export const setArchiveEndings = ([all, locked]) => Object.assign(archive, { all, locked });
const endingOf = (list, name) => {
  const lower = name.toLowerCase();
  return list.find((e) => lower.endsWith(e));
};

export const isArchive = (name) => !!endingOf(archive.all, name);
/** The endings a disk image may have (`disk_image::endings`), set once the config has come.
 *  `.vhd` (VHDL too) and `.img` are disk images only when their content says so. */
const disk = { all: [] };
export const setDiskEndings = (all) => (disk.all = all);
export const diskName = (name) => !!endingOf(disk.all, name);
/** A disk image by its name alone. */
export const diskSure = (name) => diskName(name) && !/\.(vhd|img)$/i.test(name);
/** The `.vhd` and `.img` files the preview found to be disk images (`preview::archive`, through the preview door). */
export const diskSeen = new Set();
/** The `.mat` files the preview found to be backgammon matches (`viewers::detect`): only those
 *  offer Open games, not MATLAB's. */
export const matchSeen = new Set();
/** `name` with its archive ending (.tar.gz whole) swapped for `ending`, or `ending` added. */
export const withEnding = (name, ending) => name.slice(0, name.length - (endingOf(archive.all, name)?.length ?? 0)) + ending;
/** The pack format (of `formats`, from the core) whose ending `name` has, if any. */
export const packFormat = (formats, name) => formats.find((f) => f.endings.some((e) => name.toLowerCase().endsWith(e)));
/** Whether an archive by this name can have a password: a zip or a 7z (archive::takes_password). */
export const takesPassword = (name) => !!endingOf(archive.locked, name);
/** The path segment that leads into a file's or folder's git history (history::MARKER). */
export const HISTORY = "@history";
/** The segments that lead to a repository's branches and worktrees (history::BRANCHES, WORKTREES). */
export const BRANCHES = "@branches";
export const WORKTREES = "@worktrees";
/** After `@history`: the commits of every branch. */
export const ALL = "@all";
/** After `@history`: the commits not pushed and not merged. */
export const UPSTREAM = "@upstream";
export const MARKERS = [HISTORY, BRANCHES, WORKTREES, ALL, UPSTREAM];
/** The segment after a folder that lists its ZFS dataset's snapshots (zfs::MARKER), and the one
 *  after a file that lists its package's files (bsd::PACKAGE). */
export const SNAPSHOTS = "@snapshots";
export const PACKAGE = "@package";
export const isHistory = (p) => p.split(/[\\/]/).some((s) => MARKERS.includes(s));
/** What a history path is of: the part before the marker. */
export const historyOf = (p) => p.slice(0, p.search(/[\\/]@history([\\/]|$)/));
/** What the core says when an archive is locked and wants its password (archive::LOCKED). */
export const LOCKED = "locked: a password is needed";
/** What an old picture's error starts with when a copy of it on the disk would show it: too large
 *  for memory, or a GeoTIFF only GDAL draws (pictures::NEEDS_COPY). */
export const NEEDS_COPY = "needs a copy";

export { looksLikeBom, looksLikeProvenance } from "./sniff.js";

/** How the preview pane should show a file. */
/** The last token of a game's `layout` to keep in view with the move at token `i`: the move,
 *  the variations that replace it, the next move and its variations, with their comments
 *  (`chess::pgn::view_end`, which the terminal app uses). */
export function viewEnd(layout, i) {
  let depth = 0;
  let moves = 0;
  let end = i;
  for (let j = i + 1; j < layout.length; j++) {
    const t = layout[j].t;
    if (t === "open") depth++;
    else if (t === "close" && depth === 0) return j;
    else if (t === "close") depth--;
    else if (t === "move" && depth === 0 && ++moves === 2) return end;
    else if (t === "result") return end;
    end = j;
  }
  return end;
}

/** What the panels do with a key pressed in a view that has keys of its own (a game's board or
 *  list, the BOM tree): "theirs" when it is not in one or is a function key, "panels" for Esc,
 *  which gives the keys back to the panels (blurring the view), "view" for the rest. */
export function keyOwner(el, k) {
  // Function keys with any modifier (Shift+F10 opens the action menu) and the menu key are the
  // app's everywhere.
  if (!el?.closest?.(".chess-keys, .log-keys, .block-keys") || /(^|\+)F\d+$/.test(k) || k === "Menu") return "theirs";
  return k === "Esc" ? "panels" : "view";
}

/** A click in a game's view (chess, Go, draughts, shogi, xiangqi, bridge) that gives the keys
 *  back to its board: one with the mouse (`detail` > 0) on a button there (Engine, Analyse game,
 *  Flip, a move …). A button clicked kept the focus, and ← → ↑ ↓ no longer stepped the game.
 *  Enter or Space on a button (`detail` 0) leaves the focus on it, so Tab goes on from there; a
 *  button that asks for a text (`data-prompt`) keeps it for its field. */
export function keysToBoard(target, detail) {
  return detail > 0 && !!target?.closest?.("button") && !target.closest("[data-prompt]");
}

/** A key on the chess board while one of the engine's lines is stepped through (`b`: { k, steps,
 *  at }, `at` moves of `steps` shown): → ← step it, ← on its first move or Esc go back to the
 *  game (null), Enter plays it up to the move shown ("play"). f, n and 1–5 keep it and are
 *  the board's; any other key ends it and is the board's too. (`chess.rs`'s `game_key`.) */
export function browseKey(b, key) {
  if (key === "ArrowRight") return { browse: { ...b, at: Math.min(b.at + 1, b.steps.length) }, used: true };
  if (key === "ArrowLeft" && b.at > 1) return { browse: { ...b, at: b.at - 1 }, used: true };
  if (key === "ArrowLeft" || key === "Escape") return { browse: null, used: true };
  if (key === "Enter") return { browse: b, used: "play" };
  return { browse: ["f", "n", "1", "2", "3", "4", "5"].includes(key) ? b : null, used: false };
}

/** A log by its name: `.log`, a rotated one (`app.log.1`, `syslog.2`), and /var/log's usual
 *  names without an extension (`logs::is_log_name`, which a test holds this to). */
export function isLogName(name) {
  return /(\.log|\.jsonl|\.ndjson)(\.\d+)?$|^(syslog|messages|kern\.log|auth\.log|daemon\.log|secure|maillog|access_log|error_log|dmesg)(\.\d+)?$/i.test(name);
}

/** A games file by its name: "pgn" (also packed, a SCID database's .si4 or .si5 and a ChessBase database's .cbh), "epd" (EPD and FEN), "sgf" (Go), "pdn"
 *  (draughts), "shogi" (KIF, CSA), "pbn" (bridge), "mat" (backgammon, or
 *  MATLAB's: the session tells them by their bytes), or ""
 *  (`chess::format`). A Polyglot book (.bin) is known by its bytes: `chess_is_book`. */
export function chessFormat(name) {
  const n = name.toLowerCase();
  if (/\.(pgn(\.gz|\.zst)?|si[45]|cbh|cbv)$/.test(n)) return "pgn";
  if (/\.(epd|fen)$/.test(n)) return "epd";
  if (n.endsWith(".sgf")) return "sgf";
  if (n.endsWith(".pdn")) return "pdn";
  if (/\.(kif|kifu|csa)$/.test(n)) return "shogi";
  if (n.endsWith(".pbn")) return "pbn";
  if (n.endsWith(".mat")) return "mat";
  return "";
}

/** A DhtmlXQ xiangqi game (`games::is_dhtml`): a name such files may have (`games::dhtml_name`:
 *  no ending, `.che`, `.txt`, `.dhtmlxq`, or an "ending" that is no file type's but part of the
 *  name, not 1 to 8 ASCII letters and digits) and text that starts with `[DhtmlXQ`. */
export const looksLikeDhtml = (name, text) => (!/.\.[a-z0-9]{1,8}$/i.test(name) || /\.(che|txt|dhtmlxq)$/i.test(name)) && /^\uFEFF?\s*\[DhtmlXQ/i.test(text);

/** A draw.io diagram by its name (`export::is_drawio`): `.drawio`, `.dio`, or a picture with
 *  the diagram in it, `.drawio.svg` and `.drawio.png`. */
export const isDrawio = (name) => /\.(drawio|dio|drawio\.svg|drawio\.png)$/i.test(name);

/** A neural network model Netron draws (`neural::named`); a Core ML package is a folder. A `.h5`
 *  is one only when its bytes hold a Keras model (`is_model`, in Preview). */
export const isModel = (item) => (item.is_dir ? /\.mlpackage$/i : /\.(onnx|tflite|mlmodel|keras)$/i).test(item.name);

/** Whether two listed entries say the same of the same file: every field alike, its icon too (a
 *  new listing of an unchanged file). A changed size, date or anything else makes them differ. */
export function sameEntry(a, b) {
  return a === b || (!!a && !!b && JSON.stringify(a) === JSON.stringify(b));
}

/** The core's table of which viewer shows a file (`viewers::rules`), set once the config has
 *  come (`setViewerRules`): the first rule that fits names the kind. */
let viewerRules = [];
let readsByKind = {};
export function setViewerRules(rules, reads = {}) {
  viewerRules = rules.map((r) => ({ ...r, re: r.when.re ? new RegExp(r.when.re) : null, set: new Set(r.when.endings ?? []) }));
  readsByKind = reads;
}

let schemesProbe;
/** Whether the web view plays video and sound from the app's own addresses (`asset:`, the
 *  page's own). WebKitGTK older than 2.54 does not: its GStreamer source takes no address an
 *  app registered, and every player ends in error 4 (`MEDIA_ERR_SRC_NOT_SUPPORTED`). Asked on
 *  Linux and the BSDs with an older WebKitGTK only (`media_in_memory` is set there, `Media.svelte`), with a tenth of a
 *  second of silence the page ships (`public/media-probe.wav`), on the first player shown, never
 *  while GStreamer's plugins are missing (`media_missing`: a player would take the page down).
 *  Only error 4 counts as "no": then the core is told, and says so once (`notices`). Any other
 *  answer is kept; no answer within ten seconds counts as "plays" this time and is asked again
 *  by the next player. Under `npx tauri dev` the page is the dev server's, which plays anywhere. */
export function schemesPlay() {
  return (schemesProbe ??= new Promise((done) => {
    const a = new Audio();
    let said = false;
    const end = (plays, keep = true) => {
      if (said) return;
      said = true;
      clearTimeout(timer);
      a.removeAttribute("src");
      a.load();
      if (!keep) schemesProbe = undefined;
      if (!plays) invoke("media_from_memory").catch(() => {});
      done(plays);
    };
    const timer = setTimeout(() => end(true, false), 10e3);
    a.preload = "metadata";
    a.onloadedmetadata = () => end(true);
    a.onerror = () => end(a.error?.code !== MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED);
    a.src = "/media-probe.wav";
  }));
}

/** The largest file inside an archive read whole into memory (`viewers::MAX_WHOLE`). */
export const MAX_WHOLE = 64 * 1024 * 1024;
/** What the viewer of `kind` needs of a file inside an archive (`viewers::reads`): `stream`
 *  (read as it is unpacked), `whole` (in memory, up to `MAX_WHOLE`) or `copy`. */
export function viewerReads(kind) {
  return readsByKind[kind] ?? "copy";
}

/** The module that shows each kind (`modules::of`), and the modules turned off
 *  (`[modules] off`) or left out of the build (`modules::built`), set with the config and again
 *  when it changes (`setModulesOff`). */
let moduleOf = {};
let modulesOff = new Set();
/** Modules left out of this web build (`COXSWAIN_MODULES_OUT`, vite.config.js): off too. */
const MODULES_OUT = typeof __MODULES_OUT__ === "undefined" ? [] : __MODULES_OUT__;
export function setModulesOff(of, off, rows) {
  moduleOf = of ?? {};
  modulesOff = new Set([...(off ?? []), ...(rows ?? []).filter((m) => !m.built).map((m) => m.id), ...MODULES_OUT]);
}

/** The module that would show a file of `kind`, when it is off (`modules::off_for`). */
export function moduleOff(kind) {
  const m = moduleOf[kind];
  return m && modulesOff.has(m) ? m : null;
}

/** How the preview pane should show a file (`viewers::kind_of`): `text` when its module is off. */
export function previewKind(item) {
  const kind = kindByName(item);
  return moduleOff(kind) ? "text" : kind;
}

/** `previewKind`, whatever modules are off (`viewers::by_name`, which a test holds this to). */
export function kindByName(item) {
  if (!item) return "none";
  const lower = item.name.toLowerCase();
  const ext = lower.includes(".") ? lower.split(".").pop() : "";
  for (const r of viewerRules) {
    const w = r.when;
    const fits =
      w.m === "dir" ? item.is_dir && (!r.re || r.re.test(lower)) : !item.is_dir && (w.m === "name" ? r.re.test(lower) : w.m === "ending" ? r.set.has(ext) : w.suffixes.some((x) => lower.endsWith(x)));
    if (fits) return r.kind;
  }
  return "text";
}

/** The action an F-key runs: none while picking and the action is one pick mode refuses. */
export function fkeyAction(act, pick, refused) {
  return act && !(pick && refused.includes(act)) ? act : undefined;
}

/** A link made safe to show and open, asked of core (`coxswain_core::preview::weblink`, the one
 *  rule both apps follow): `{ href, host }`, where `href` is both what is shown and what opens, or
 *  null when the link must not open. */
export const webLink = (l) => invoke("web_link", { link: l }).then((r) => (r ? { href: r[0], host: r[1] } : null));

/** Which question about the vectors' model is the last: working one out takes seconds, and an
 *  answer to an older one is dropped, or it would save a model the user has left. */
let vectorsAsked = 0;
/** Settings to save that may change the vectors' model or where the files' text goes: made by `go`
 *  when that means nothing, else its question (`{ why, again }`) is given to `show`. What it costs not known is an error for the
 *  caller to show: the change is never made unasked. */
export async function vectorsQuestion(changes, go, show, ask = invoke) {
  const mine = ++vectorsAsked;
  let question;
  try {
    question = await ask("meaning_change", { changes });
  } catch (e) {
    if (mine === vectorsAsked) throw e;
    return;
  }
  if (mine !== vectorsAsked) return;
  if (question) show(question);
  else await go();
}

/** `f`, each call started once the one before it has ended, failed or not. */
export function inTurn(f) {
  let last = Promise.resolve();
  return (...args) => {
    const done = last.then(() => f(...args));
    last = done.catch(() => {});
    return done;
  };
}
