// The logic of the preview drawn in blocks (Blocks.svelte, gui/src-tauri/src/blocks.rs): which
// parts of a large block to fetch, a tree's open branches as one list, what a key does, how a
// grid's symbol is drawn. No DOM here, so node --test runs it.

/** Lines, rows or nodes are fetched in chunks of this many, so a scroll asks again only at a
 *  chunk's edge, and what is fetched is kept. */
export const CHUNK = 200;

/** The chunks (`[from, to)`) to fetch so rows `first..last` and a screen around them are on
 *  hand. `asked` maps a chunk's start to the end it was asked up to: a chunk is asked again only
 *  when the count has grown past that (a list still filling keeps its revision). */
export function chunksFor(first, last, count, asked) {
  const margin = Math.max(CHUNK / 2, last - first);
  const a = Math.max(0, first - margin);
  const b = Math.min(count, last + margin);
  const out = [];
  for (let c = Math.floor(a / CHUNK) * CHUNK; c < b; c += CHUNK) {
    const end = Math.min(count, c + CHUNK);
    if ((asked.get(c) ?? -1) < end) out.push([c, end]);
  }
  return out;
}

/** A text block that wraps (a game's move text) is drawn whole, its lines wrapped, up to this
 *  many lines; a longer one is drawn as rows like any text, each row cut at the edge. */
export const WRAP_MOST = 2000;

/** The tab last chosen in tabs with these labels (joined by U+0001), for this run of the app:
 *  the next file's tabs open there (Block.svelte). */
export const chosenTabs = new Map();

/** Fetched parts of one large block at one revision: items by index, the chunks asked (start
 *  to end), marks, a tree's children and open nodes, a pager's pages, a blob's URL. */
export function store() {
  return { items: new Map(), asked: new Map(), marks: new Map(), kids: new Map(), open: new Map(), pages: new Map(), url: null, hits: null, dropped: false };
}

/** What `key` (as `keyString` writes it) does in a block of `type`: the keys every preview in
 *  blocks has, the same as in the terminal app (`coxswain_core::preview_keys::KEYS`, which F1
 *  lists). Null when the preview leaves the key to a button or the app. */
export function keyAct(type, key, steps = false) {
  if (key === "Tab") return { focus: 1 };
  if (key === "Shift+Tab") return { focus: -1 };
  if (key === "Enter") return "pick";
  if (key === "Esc") return "cancel";
  const list = type === "text" || type === "bytes" || type === "table" || type === "tree";
  if (list) {
    const a = { Up: { move: [0, -1] }, Down: { move: [0, 1] }, PageUp: { screen: -1 }, PageDown: { screen: 1 }, Home: { ends: false }, End: { ends: true } }[key];
    if (a) return a;
    if (type === "tree" && (key === "Right" || key === "Left")) return { open: key === "Right" };
    // A table's ← →: sideways a column at a time, as in the terminal app (#1561).
    if (type === "table" && (key === "Right" || key === "Left")) return { column: key === "Right" ? 1 : -1 };
    // Text and bytes: ← → scroll long lines sideways, W wraps them, as in the terminal app (#1571).
    if ((type === "text" || type === "bytes") && (key === "Right" || key === "Left")) return { side: key === "Right" ? 1 : -1 };
    if (type === "text" && key === "w") return "wrap";
    // G goes to a line, L turns the line numbers on and off, P is the terminal app's pager (#1576).
    if (type === "text" && (key === "g" || key === "l" || key === "p")) return { g: "goto", l: "numbers", p: "pager" }[key];
    if ((type === "table" || type === "tree") && key === "s") return "sort";
    if ((type === "table" || type === "text") && key === "/") return "filter";
    if ((type === "table" || type === "text") && (key === "n" || key === "Shift+N")) return { hit: key === "n" ? 1 : -1 };
    return null;
  }
  // A board that steps (`GridKeys::Step`): the arrows walk the game, ↑ ↓ to another variation.
  if (type === "grid" && steps) return { Left: { step: { by: -1 } }, Right: { step: { by: 1 } }, Up: { step: { aside: -1 } }, Down: { step: { aside: 1 } }, Home: { step: "first" }, End: { step: "last" } }[key] ?? null;
  if (type === "grid") return { Left: { move: [-1, 0] }, Right: { move: [1, 0] }, Up: { move: [0, -1] }, Down: { move: [0, 1] } }[key] ?? null;
  if (type === "pager" || type === "timeline") {
    const page = type === "timeline" ? 10 : 1;
    return { Left: { step: { by: -1 } }, Up: { step: { by: -1 } }, Right: { step: { by: 1 } }, Down: { step: { by: 1 } }, PageUp: { step: { by: -page } }, PageDown: { step: { by: page } }, Home: { step: "first" }, End: { step: "last" } }[key] ?? null;
  }
  if (type === "tabs") return { Left: { tab: -1 }, Right: { tab: 1 } }[key] ?? null;
  return null;
}

/** G's line typed, for a text of `count` lines (`{ n, exact }`): the row to go to (past the last
 *  line, the last), "later" for one past the lines read so far while the count is not done, "no"
 *  for text that is no number, null for an empty text. */
export function goLine(typed, count) {
  if (!/^\d+$/.test(typed)) return "no";
  const line = Math.max(1, Number(typed));
  const n = count?.n ?? 0;
  if (line > n && !count?.exact) return "later";
  return n > 0 ? Math.min(n, line) - 1 : null;
}

/** The most characters a table's column is given, as in the terminal app (`draw_table`). */
export const COLUMN_MOST = 40;

/** How many character cells `s` takes, as the terminal app counts them (unicode-width): East
 *  Asian wide characters and emoji 2, combining marks and joiners none, the rest 1.
 *  shortcut: the main wide ranges only, not unicode-width's full table; widen it if a script
 *  shows cut where the terminal app does not. */
const WIDE = /[\u1100-\u115F\u2E80-\u303E\u3041-\u33FF\u3400-\u4DBF\u4E00-\u9FFF\uA000-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE4F\uFF00-\uFF60\uFFE0-\uFFE6\u{20000}-\u{3FFFD}]|\p{Emoji_Presentation}/u;
const ZERO = /[\p{Mn}\p{Me}\u200B-\u200F\uFE00-\uFE0F]/u;
export function textWidth(s) {
  let n = 0;
  for (const c of s) n += ZERO.test(c) ? 0 : WIDE.test(c) ? 2 : 1;
  return n;
}

/** A table's column widths in characters, as the terminal app has them: each as wide as its
 *  name (and a sort arrow) or its widest cell seen so far (`rows`, each a list of cells as span
 *  lists), within `COLUMN_MOST`. They only grow (`was`) while the rows come in. */
export function widen(was, columns, rows) {
  const w = columns.map((c, j) => Math.min(COLUMN_MOST, Math.max(was?.[j] ?? 0, textWidth(c) + 2)));
  for (const r of rows) r?.forEach((cell, j) => j < w.length && (w[j] = Math.min(COLUMN_MOST, Math.max(w[j], (cell ?? []).reduce((n, s) => n + textWidth(s.t), 0)))));
  return w;
}

/** A table column's flex: its width, but never wider than the row, so a pane narrower than it
 *  shows the start of the value with `…`; the last column takes what is left. */
export const columnFlex = (widths, j) => `${j === widths.length - 1 ? 1 : 0} 0 min(${widths[j]}ch, 100%)`;

/** Pixels of a wheel turned sideways that move a table a column (about a mouse notch); a
 *  pause longer than `WHEEL_PAUSE` ms starts the count again. */
export const WHEEL_COLUMN = 100;
export const WHEEL_PAUSE = 400;

/** A wheel turned over a table: `{ by, carry }`, the columns it moves and what is carried to
 *  the next turn (`carry`: `{ px, at }`), or null when it goes up or down (the rows'). The
 *  dominant axis decides; Shift turns a plain wheel sideways. A wheel that counts lines or pages
 *  moves a column a turn; pixels a column each `WHEEL_COLUMN`; a turn the other way or after a
 *  pause drops what was carried. */
export function wheelColumns(carry, { deltaX, deltaY, deltaMode, shiftKey, timeStamp }) {
  const [x, y] = shiftKey && !deltaX ? [deltaY, 0] : [deltaX, deltaY];
  if (Math.abs(x) <= Math.abs(y)) return null;
  if (deltaMode !== 0) return { by: Math.sign(x), carry: { px: 0, at: timeStamp } };
  let px = carry?.px ?? 0;
  if (Math.sign(px) === -Math.sign(x) || timeStamp - (carry?.at ?? -Infinity) > WHEEL_PAUSE) px = 0;
  px += x;
  const by = Math.trunc(px / WHEEL_COLUMN) || 0;
  return { by, carry: { px: px - by * WHEEL_COLUMN, at: timeStamp } };
}

/** Whether `key` goes past the focused block `b` to the buttons: one of the keys a block has
 *  only where it uses it (`scoped`, `preview_keys::SCOPED`) that `b` leaves free (its `free`,
 *  from `preview_keys::taken_by`). */
export const leftToButtons = (b, key, scoped) => scoped.includes(key) && !!b?.free?.includes(key);

/** The sort after `s`: a table or tree not sorted by column 0 up; sorted up, the same column
 *  down; down, the next column up. `[column, descending]`. */
export function nextSort(sorted, columns) {
  if (!sorted) return [0, false];
  if (!sorted[1]) return [sorted[0], true];
  return [(sorted[0] + 1) % Math.max(1, columns), false];
}

/** The button whose usable key is `key`: buttons of every buttons block of the view. */
export function buttonFor(view, key) {
  for (const b of view?.blocks ?? []) {
    if (b?.type !== "buttons") continue;
    const hit = b.buttons.find((x) => x.enabled && x.key && x.key === key);
    if (hit) return hit;
  }
  return null;
}

/** Where the links of an answer of Ask go, each address once, in their order
 *  (`coxswain_core::answer::links`). */
export function linksOf(blocks) {
  const to = new Set();
  const all = (v) => {
    if (v?.href) to.add(v.href);
    else if (v && typeof v === "object") Object.values(v).forEach(all);
  };
  all(blocks);
  return [...to];
}

/** Every button of a view, for the action menu, F9 and F1. */
export function buttonsOf(view) {
  return (view?.blocks ?? []).flatMap((b) => (b?.type === "buttons" ? b.buttons : []));
}

/** Whether a link is meant for the browser or the mail program (it then asks first, `webLink`)
 *  rather than the session's (`follow`). */
export const isWeb = (l) => /^(https?|mailto):/i.test(l);

/** The longest address that may open, counted after percent-encoding. */
const LONGEST_LINK = 2048;

/** A link made safe to show and open, stricter than the terminal app: an http(s) address with a
 *  host of at most 253 characters (labels of 63), so its end stays on screen, and no user name
 *  (`https://bank.example@evil.example`), the host in ASCII (punycode, so a look-alike letter
 *  shows as `xn--`); or a `mailto:` link to plain addresses with at most a subject and a body,
 *  whose recipients stand for the host. Every byte
 *  that is not printable ASCII is percent-encoded, so no bidi mark, invisible letter or space
 *  can hide. `href` is both what is shown and what opens. Null when the link must not open. */
export function webLink(l) {
  let u;
  try {
    u = new URL(l);
  } catch {
    return null;
  }
  const mail = u.protocol === "mailto:";
  let host = u.hostname;
  if (!mail) {
    if ((u.protocol !== "https:" && u.protocol !== "http:") || u.username || u.password) return null;
    if (!host || host.length > 253 || /[^\x21-\x7e]/.test(host) || host.split(".").some((p) => p.length > 63)) return null;
  }
  const href = Array.from(new TextEncoder().encode(u.href), (b) =>
    b > 0x20 && b < 0x7f ? String.fromCharCode(b) : "%" + b.toString(16).toUpperCase().padStart(2, "0"),
  ).join("");
  if (mail) {
    // Plain addresses only (no `%2C` that the mail program reads as one more), and no query
    // that adds recipients or attachments the host line would not show.
    // Split at the first `?` only, and refuse a second one, so what is checked is what the mail
    // program reads.
    const rest = href.slice("mailto:".length);
    const q = rest.indexOf("?");
    const to = q < 0 ? rest : rest.slice(0, q);
    const query = q < 0 ? "" : rest.slice(q + 1);
    // A line break is a body's own, never a subject's (it would start a header of its own); no
    // `;`, `%26` or `%25` that a looser mail program reads as one more field, no NUL.
    const pairs = [...new URLSearchParams(query)];
    const fine = pairs.every(([k, v]) => /^body$/i.test(k) || (/^subject$/i.test(k) && !/[\x00-\x1f\x7f\u0085\u2028\u2029\ufffd]/.test(v)));
    if (/[?;#]|%2[56]|%00/i.test(query) || href.includes("#") || to.length > 253 || !/^[\w.+-]+@[\w.-]+(,[\w.+-]+@[\w.-]+)*$/.test(to) || !fine)
      return null;
    host = to;
  }
  return !host || href.length > LONGEST_LINK ? null : { href, host };
}

const CHESS = { K: "♔", Q: "♕", R: "♖", B: "♗", N: "♘", P: "♙" };
const CHESS_BLACK = { K: "♚", Q: "♛", R: "♜", B: "♝", N: "♞", P: "♟" };

/** Shogi kanji by SFEN letter, plain and promoted (`shogi::glyph`). */
const SG = { P: "歩", L: "香", N: "桂", S: "銀", G: "金", B: "角", R: "飛", K: "玉" };
const SGP = { P: "と", L: "杏", N: "圭", S: "全", B: "馬", R: "龍" };
/** Xiangqi pieces by FEN letter, Red's upper case (`xiangqi::glyph`). */
const XQ = { K: "帥", A: "仕", B: "相", N: "傌", R: "俥", C: "炮", P: "兵", k: "將", a: "士", b: "象", n: "馬", r: "車", c: "砲", p: "卒" };

/** A grid's symbol `family:code`: its text (a picture's alt text), the class it is drawn with,
 *  and for the games' pieces the app's own picture (`src`, a fixed path built only from a code
 *  the patterns allow, so a plugin's symbol can name no other file), whether it is turned round
 *  (`turn`: Gote's shogi pieces) and its tooltip (`tip`). Families the app draws: chess,
 *  draughts, shogi, xiangqi and go (pictures), and a Go board's star point (`go:+`); `text:`
 *  and any other family show their code. */
export function symbol(s) {
  if (!s) return { text: "", cls: "" };
  // A text cell is shown whole, spaces and all (a bridge hand).
  if (s.startsWith("text:")) return { text: s.slice(5), cls: "code" };
  // Only `family:code` with no space is a symbol; any other text (an option "Time: 10:30") is
  // shown whole.
  if (!/^[a-z]+:\S+$/.test(s)) return { text: s, cls: "" };
  const i = s.indexOf(":");
  const [family, code] = [s.slice(0, i), s.slice(i + 1)];
  if (family === "chess" && /^[wb][KQRBNP]$/.test(code)) return { text: (code[0] === "w" ? CHESS : CHESS_BLACK)[code[1]], cls: "piece", src: `vendor/chess-pieces/${code}.svg` };
  if (family === "draughts" && /^[wb][MK]$/.test(code)) return { text: code, cls: "piece", src: `vendor/game-pieces/draughts-${code[0]}${code[1].toLowerCase()}.svg` };
  const sg = family === "shogi" && /^(\+?)([PLNSGBRK]|[plnsgbrk])$/.exec(code);
  if (sg) {
    const up = sg[2].toUpperCase();
    const gote = sg[2] !== up;
    const promoted = sg[1] === "+" && up !== "G" && up !== "K";
    return { text: code, cls: "piece", src: `vendor/game-pieces/shogi-${promoted ? "p" : ""}${up}.svg`, turn: gote, tip: promoted ? SGP[up] : up === "K" && gote ? "王" : SG[up] };
  }
  if (family === "xiangqi" && /^[rb][KABNRCP]$/.test(code)) {
    const letter = code[1].toLowerCase();
    return { text: code, cls: "piece", src: `vendor/game-pieces/xiangqi-${code[0]}${letter}.svg`, tip: XQ[code[0] === "r" ? code[1] : letter] };
  }
  if (family === "go" && (code === "b" || code === "w")) return { text: code === "b" ? "●" : "○", cls: `stone ${code}`, src: `vendor/game-pieces/go-${code}.svg` };
  if (family === "go" && code === "+") return { text: "", cls: "star" };
  return { text: code, cls: "code" };
}

/** What a grid is drawn as, by its cells: the board of `chess`, `draughts`, `shogi`, `xiangqi`
 *  or `go` (the family of its first piece), `cards` when every cell is text (a bridge table,
 *  an auction), `go` for any other grid on `points` (a Go board with no stone yet), or "" for
 *  any other grid. */
export function boardOf(cells, points = false) {
  let text = true;
  for (const c of cells ?? []) {
    const s = c?.[0];
    if (!s || s.startsWith("text:")) continue;
    const f = /^([a-z]+):/.exec(s)?.[1];
    if (["chess", "draughts", "shogi", "xiangqi", "go"].includes(f)) return f;
    text = false;
  }
  if (points) return "go";
  return text ? "cards" : "";
}

/** A text cell's words, hearts and diamonds in red (a hand "♠AK ♥QJ", a call "1♦"); `lines`
 *  when every word is a suit, as a hand's are, so each goes on a line of its own. */
export function cardWords(text) {
  const words = text
    .split(" ")
    .filter(Boolean)
    .map((t) => ({ t, red: /[♥♦]/.test(t) }));
  return { words, lines: words.length > 1 && words.every((w) => /^[♠♥♦♣]/.test(w.t)) };
}

/** A tint (`preview::Tint`: "green", "red", "yellow", "blue", or none) as a class; anything
 *  else draws no colour. */
export const tintClass = (t) => (["green", "red", "yellow", "blue"].includes(t) ? `tint-${t}` : "");

/** The `pickable` mark (`preview::Marks::PICKABLE`): a thing a pick goes to. */
export const PICKABLE = 1 << 5;

/** The rows a block draws from store `s`, for the Block that draws them (`lists`, its own
 *  map): one list per store and Block, whose length (`count`) and rows (`at`) follow what
 *  lands, so a fetch draws again without Rows taking it for a new list. Kept by the Block, not
 *  on the store: a block drawn anew (its place in the view moved) reads its own count, never
 *  the one of the Block that drew it before (#1566). */
export function rowList(lists, s, count, at) {
  let l = lists.get(s);
  if (!l) {
    l = {
      listed: 0,
      get length() {
        return count();
      },
      slice(a, z) {
        const n = count();
        return Array.from({ length: Math.max(0, Math.min(z, n) - a) }, (_, j) => at(a + j));
      },
    };
    lists.set(s, l);
  }
  return l;
}

/** The keys a container draws its children (indices into `view.blocks`) by: each block's id,
 *  so a block whose place in the view moved (a note or a choice shown before it) stays the same
 *  Block, its focus, cursor and fetched rows kept (#1566). A child without an id, or with one a
 *  child before it has, is keyed by its place. */
export function childKeys(view, children) {
  const seen = new Set();
  return children.map((c) => {
    const id = view.blocks[c]?.id;
    if (id === undefined || seen.has(id)) return `@${c}`;
    seen.add(id);
    return id;
  });
}

/** Marks as classes (`preview::Marks`). */
export function markClasses(m) {
  return ["selected", "target", "last", "alert", "hit", "pickable"].filter((_, i) => m & (1 << i)).join(" ");
}

/** A count as the user reads it: "120", or "120+" while still counting. */
export const countText = (c) => (c ? `${c.n}${c.exact ? "" : "+"}` : "");

/** How deep a tree's branches open. */
export const MAX_TREE_DEPTH = 64;

/** A tree's open branches as one list. `open` maps a node key to its child count (or is absent
 *  when closed); `kids(parent)` gives what was fetched of a parent's children (a Map by index,
 *  each `{ id, count }`). Returns `{ length, at(i) }`: `at` gives `{ parent, index, depth, node }`
 *  (`node` undefined until fetched). Open branches cut their parent's run in segments, so a tree
 *  of a million roots costs the open branches, not the roots. */
export function treeList(rootCount, open, kids) {
  const segs = [];
  /** The open nodes on the way down: a node whose id repeats one of them (a plugin's symlink
   *  loop) is drawn closed, and no branch goes deeper than `MAX_TREE_DEPTH`. */
  const path = new Set();
  const walk = (parent, count, depth) => {
    const fetched = kids(parent);
    const opened = [];
    if (depth < MAX_TREE_DEPTH) for (const [i, n] of fetched) if (n && open.has(n.id) && !path.has(n.id)) opened.push(i);
    opened.sort((a, b) => a - b);
    let from = 0;
    for (const i of opened) {
      if (i >= count) break;
      segs.push({ parent, from, to: i + 1, depth });
      const id = fetched.get(i).id;
      path.add(id);
      walk(id, open.get(id), depth + 1);
      path.delete(id);
      from = i + 1;
    }
    if (from < count) segs.push({ parent, from, to: count, depth });
  };
  walk(null, rootCount, 0);
  const starts = [];
  let length = 0;
  for (const s of segs) {
    starts.push(length);
    length += s.to - s.from;
  }
  return {
    length,
    segs,
    starts,
    at(i) {
      let lo = 0;
      let hi = segs.length - 1;
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if (starts[mid] <= i) lo = mid;
        else hi = mid - 1;
      }
      const s = segs[lo];
      const index = s.from + (i - starts[lo]);
      return { parent: s.parent, index, depth: s.depth, node: kids(s.parent).get(index) };
    },
  };
}

/** What the line for a file a session asks for (`pick_file`) starts as: the file under the other
 *  pane's cursor, unless that is a folder or the file previewed. */
export function pickStart(other, previewed) {
  return other && !other.is_dir && other.path !== previewed ? other.path : "";
}

/** A queue that runs what it is given one after another: each call's work starts once the
 *  one before has ended, failed or not. A session's events go through one, so their answers come
 *  back in the order they were sent (#1454). */
export function serial() {
  let last = Promise.resolve();
  return (work) => (last = last.then(work, work));
}

/** The first link on a text line (`{ t, l }` spans): Enter on the line follows it, as in the
 *  terminal app; undefined when it has none. */
export const lineLink = (line) => (Array.isArray(line) ? line.find((s) => s.l !== undefined)?.l : undefined);

/** The row of a tree's node by its parent (null: a root) and index, in `treeList`'s list; -1
 *  while a branch above it is closed (#1358). */
export function rowOf(t, parent, index) {
  for (let k = 0; k < t.segs.length; k++) {
    const s = t.segs[k];
    if (s.parent === parent && s.from <= index && index < s.to) return t.starts[k] + index - s.from;
  }
  return -1;
}

/** The bytes as hex lines of 16: `[offset, hex, text]`. */
export function hexLines(bytes, start) {
  const out = [];
  for (let i = 0; i < bytes.length; i += 16) {
    const row = bytes.subarray(i, i + 16);
    const hex = Array.from(row, (b) => b.toString(16).padStart(2, "0")).join(" ");
    const text = Array.from(row, (b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : ".")).join("");
    out.push([(start + i).toString(16).padStart(8, "0"), hex, text]);
  }
  return out;
}

/** Base64 to bytes. */
export function unbase64(s) {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** highlight.js's HTML of several lines, as one HTML string a line: the spans open at a line's
 *  end are closed there and opened again on the next, so each line stands alone (a comment that
 *  goes on over three lines is coloured on each). highlight.js escapes the text itself: `<` in
 *  it comes as `&lt;`, so every `<` here starts one of its tags. */
export function htmlLines(html) {
  const out = [];
  const open = [];
  let cur = "";
  for (const m of html.matchAll(/(<span[^>]*>)|(<\/span>)|(\n)|([^<\n]+)/g)) {
    if (m[1]) {
      open.push(m[1]);
      cur += m[1];
    } else if (m[2]) {
      open.pop();
      cur += m[2];
    } else if (m[3]) {
      out.push(cur + "</span>".repeat(open.length));
      cur = open.join("");
    } else cur += m[4];
  }
  out.push(cur + "</span>".repeat(open.length));
  return out;
}

/** How long a pointer pressed or a key counts for what it set off. */
export const GESTURE = 1000;

/** Whether a redraw's fetch that a session stopped while idle refused (`err`) is asked again as
 *  the user's, which wakes it: only when it was asked within `GESTURE` ms of one of the user's in
 *  the preview (`since`, ms), so a view that redraws by itself (a busy plugin's) never undoes
 *  the idle stop, nor saves a gesture up for later. */
export const wakes = (redraw, err, since) => redraw && String(err) === "stopped" && since < GESTURE;

/** How long the user counts as in a plugin's web page after they last did something there. */
export const IN_FRAME = 60_000;

/** Whether the user is in a plugin's web page, so that a message of its script counts as theirs:
 *  the window has the focus, the pointer is over the page or the focus is in it, and they entered
 *  it, clicked or typed there (`since`, ms) within `IN_FRAME`. A pointer left resting over it, or
 *  another window in front, is nobody. */
export const userIn = (over, focused, window, since) => window && (over || focused) && since < IN_FRAME;

/** How recently the pointer must have moved in the app for its coming over a plugin's web page to be
 *  the user's entering it (ms): a page that opens under a resting pointer is not entered (#1528). */
export const MOVED = 500;

/** Whether the pointer coming over a plugin's web page is the user entering it: a touch or a pen
 *  (`type`, the event's `pointerType`), or a mouse that moved in the app `sinceMove` ms ago, on its
 *  way in. A mouse that comes from outside the window straight onto the page enters with its first
 *  click or key there. */
export const entered = (sinceMove, type = "mouse") => type !== "mouse" || sinceMove < MOVED;

/** Whether the focus that came into a plugin's web page (`inside`) was brought by the user: by Tab
 *  (`sinceTab`, ms) or a press or a key in the page (`acted`). Its own script can take it at any
 *  time, also while the pointer rests over it. */
export const frameFocus = (inside, sinceTab, acted) => inside && (sinceTab < 1000 || acted);

/** Longer than a page counts as used after a press or a key (some five seconds, ms). */
export const AROUND = 7000;

/** Whether the user did something in a plugin's web page: the app's page counts as used
 *  (`active`), and not for what they did in the app around it, `sinceAround` ms ago. */
export const usedInside = (active, sinceAround) => active && sinceAround >= AROUND;

/** Whether a click on Save is meant for it (`detail`, the event's count of clicks): not the second
 *  click of a double click on the button that proposed the change. A press begun before Save was
 *  shown never ends as a click on it. */
export const meant = (detail) => detail < 2;

/** Whether a fetch for rows `now` (`"first:last"`) is the user's: a scroll moved the range drawn
 *  `was` to another. The first draw and the same range again (a count grown) are redraws, which
 *  keep no session alive. */
export const userRange = (was, now) => was !== "" && was !== now;

/** How many pages a pager keeps either side of the one shown. */
export const PAGES_KEPT = 2;

/** Drops the pages of `pages` (a Map by page number) more than `PAGES_KEPT` from `at`. */
export function keepNear(pages, at) {
  for (const k of [...pages.keys()]) if (Math.abs(k - at) > PAGES_KEPT) pages.delete(k);
}

/** Drops a store's tiles (`items` keys `tile l/c/r`, blob URLs) whose key is not in `keep`, and
 *  forgets they were asked; `revoke` frees each URL. */
export function dropTiles(s, keep, revoke) {
  for (const [k, url] of [...s.items]) {
    if (typeof k !== "string" || !k.startsWith("tile ") || keep.has(k)) continue;
    if (url) revoke(url);
    s.items.delete(k);
    s.asked.delete(k);
  }
}

/** Where a new file made from a file inside an archive may go (Compare's question bar): beside
 *  the archive, another folder, and inside it only when it can be written. None for a file on
 *  the disk. */
export function whereChoices(archived) {
  if (!archived) return [];
  return archived.writable ? ["beside", "folder", "inside"] : ["beside", "folder"];
}

/** The `place` `preview_decide` takes for the choice made: none for a file on the disk; a typed
 *  folder as `{ folder }`; a choice not offered (inside a read-only archive) as beside. */
export function placeFor(archived, where, folder) {
  if (!archived) return null;
  if (where === "folder") return { folder };
  return whereChoices(archived).includes(where) ? where : "beside";
}
