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

/** Fetched parts of one large block at one revision: items by index, the chunks asked (start
 *  to end), marks, a tree's children and open nodes, a pager's pages, a blob's URL. */
export function store() {
  return { items: new Map(), asked: new Map(), marks: new Map(), kids: new Map(), open: new Map(), pages: new Map(), url: null, hits: null, dropped: false };
}

/** What `key` (as `keyString` writes it) does in a block of `type`: the keys every preview in
 *  blocks has, the same as in the terminal app (`coxswain_core::preview_keys::KEYS`, which F1
 *  lists). Null when the preview leaves the key to a button or the app. */
export function keyAct(type, key) {
  if (key === "Tab") return { focus: 1 };
  if (key === "Shift+Tab") return { focus: -1 };
  if (key === "Enter") return "pick";
  if (key === "Esc") return "cancel";
  const list = type === "text" || type === "bytes" || type === "table" || type === "tree";
  if (list) {
    const a = { Up: { move: [0, -1] }, Down: { move: [0, 1] }, PageUp: { screen: -1 }, PageDown: { screen: 1 }, Home: { ends: false }, End: { ends: true } }[key];
    if (a) return a;
    if (type === "tree" && (key === "Right" || key === "Left")) return { open: key === "Right" };
    if ((type === "table" || type === "tree") && key === "s") return "sort";
    if ((type === "table" || type === "text") && key === "/") return "filter";
    if ((type === "table" || type === "text") && (key === "n" || key === "Shift+N")) return { hit: key === "n" ? 1 : -1 };
    return null;
  }
  if (type === "grid") return { Left: { move: [-1, 0] }, Right: { move: [1, 0] }, Up: { move: [0, -1] }, Down: { move: [0, 1] } }[key] ?? null;
  if (type === "pager" || type === "timeline") {
    const page = type === "timeline" ? 10 : 1;
    return { Left: { step: { by: -1 } }, Up: { step: { by: -1 } }, Right: { step: { by: 1 } }, Down: { step: { by: 1 } }, PageUp: { step: { by: -page } }, PageDown: { step: { by: page } }, Home: { step: "first" }, End: { step: "last" } }[key] ?? null;
  }
  if (type === "tabs") return { Left: { tab: -1 }, Right: { tab: 1 } }[key] ?? null;
  return null;
}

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

/** Every button of a view, for the action menu, F9 and F1. */
export function buttonsOf(view) {
  return (view?.blocks ?? []).flatMap((b) => (b?.type === "buttons" ? b.buttons : []));
}

/** A web address a link may open in the browser, after the user has seen it whole; anything
 *  else is the session's (`follow`). */
export const isWeb = (l) => /^https?:\/\/[^\s]+$/i.test(l);

const CHESS = { K: "♔", Q: "♕", R: "♖", B: "♗", N: "♘", P: "♙" };
const CHESS_BLACK = { K: "♚", Q: "♛", R: "♜", B: "♝", N: "♞", P: "♟" };

/** A grid's symbol `family:code`, as text and the class it is drawn with. Families the app
 *  draws: chess (figurines), go (stones); `text:` and any other family show their code.
 *  shortcut: figurines and stones, not the app's piece art; the games' part (#1350) draws it. */
export function symbol(s) {
  if (!s) return { text: "", cls: "" };
  // Only `family:code` with no space is a symbol; any other text (an option "Time: 10:30") is
  // shown whole.
  if (!/^[a-z]+:\S+$/.test(s)) return { text: s, cls: "" };
  const i = s.indexOf(":");
  const [family, code] = [s.slice(0, i), s.slice(i + 1)];
  if (family === "chess" && /^[wb][KQRBNP]$/.test(code)) return { text: (code[0] === "w" ? CHESS : CHESS_BLACK)[code[1]], cls: `piece ${code[0]}` };
  if (family === "go" && (code === "b" || code === "w")) return { text: code === "b" ? "●" : "○", cls: `stone ${code}` };
  return { text: code, cls: "code" };
}

/** A tint (`preview::Tint`: "green", "red", "yellow", "blue", or none) as a class; anything
 *  else draws no colour. */
export const tintClass = (t) => (["green", "red", "yellow", "blue"].includes(t) ? `tint-${t}` : "");

/** The `pickable` mark (`preview::Marks::PICKABLE`): a thing a pick goes to. */
export const PICKABLE = 1 << 5;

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
