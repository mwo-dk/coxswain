// The logic of the preview drawn in blocks (Blocks.svelte, gui/src-tauri/src/blocks.rs): which
// parts of a large block to fetch, a tree's open branches as one list, what a key does, how a
// grid's symbol is drawn. No DOM here, so node --test runs it.

/** Lines, rows or nodes are fetched in chunks of this many, so a scroll asks again only at a
 *  chunk's edge, and what is fetched is kept. */
export const CHUNK = 200;

/** The chunks (`[from, to)`) to fetch so rows `first..last` and a screen around them are on
 *  hand, skipping those `have` (a Set of chunk starts) holds or asked for already. */
export function chunksFor(first, last, count, have) {
  const margin = Math.max(CHUNK / 2, last - first);
  const a = Math.max(0, first - margin);
  const b = Math.min(count, last + margin);
  const out = [];
  for (let c = Math.floor(a / CHUNK) * CHUNK; c < b; c += CHUNK) {
    if (!have.has(c)) out.push([c, Math.min(count, c + CHUNK)]);
  }
  return out;
}

/** Fetched parts of one large block: by index, and which chunks were asked for. */
export function store() {
  return { items: new Map(), asked: new Set() };
}

/** What a block is, for its keys (`preview_keys::Focused`). */
export function focusKind(type) {
  if (type === "grid" || type === "pager" || type === "timeline") return type;
  if (type === "text" || type === "table" || type === "tree") return "list";
  return "other";
}

/** What `key` (as `keyString` writes it) does in a block of `type`, by the keys the session
 *  gave (`preview_open`'s `keys`); null when the preview leaves it to the app or a button. */
export function keyAct(keys, type, key) {
  return keys?.[focusKind(type)]?.[key] ?? null;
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
  const i = s.indexOf(":");
  const [family, code] = i < 0 ? ["text", s] : [s.slice(0, i), s.slice(i + 1)];
  if (family === "chess" && /^[wb][KQRBNP]$/.test(code)) return { text: (code[0] === "w" ? CHESS : CHESS_BLACK)[code[1]], cls: `piece ${code[0]}` };
  if (family === "go" && (code === "b" || code === "w")) return { text: code === "b" ? "●" : "○", cls: `stone ${code}` };
  return { text: code, cls: "code" };
}

/** Marks as classes (`preview::Marks`). */
export function markClasses(m) {
  return ["selected", "target", "last", "alert", "hit", "pickable"].filter((_, i) => m & (1 << i)).join(" ");
}

/** A count as the user reads it: "120", or "120+" while still counting. */
export const countText = (c) => (c ? `${c.n}${c.exact ? "" : "+"}` : "");

/** A tree's open branches as one list. `open` maps a node key to its child count (or is absent
 *  when closed); `kids(parent)` gives what was fetched of a parent's children (a Map by index,
 *  each `{ id, count }`). Returns `{ length, at(i) }`: `at` gives `{ parent, index, depth, node }`
 *  (`node` undefined until fetched). Open branches cut their parent's run in segments, so a tree
 *  of a million roots costs the open branches, not the roots. */
export function treeList(rootCount, open, kids) {
  const segs = [];
  const walk = (parent, count, depth) => {
    const fetched = kids(parent);
    const opened = [];
    for (const [i, n] of fetched) if (n && open.has(n.id)) opened.push(i);
    opened.sort((a, b) => a - b);
    let from = 0;
    for (const i of opened) {
      if (i >= count) break;
      segs.push({ parent, from, to: i + 1, depth });
      walk(fetched.get(i).id, open.get(fetched.get(i).id), depth + 1);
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
