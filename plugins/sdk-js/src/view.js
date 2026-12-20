// Views and their blocks, built within the limits the host checks (crates/coxswain-core/src/
// plugins/check.rs): Coxswain refuses a view past a limit as a whole. No host import here, so
// these run (and are tested) in Node too.
/// <reference path="../types/preview.d.ts" />
import * as L from "./limits.js";

/** @typedef {import('coxswain:preview/types@0.2.0').View} View */
/** @typedef {import('coxswain:preview/types@0.2.0').Block} Block */
/** @typedef {import('coxswain:preview/types@0.2.0').Span} Span */
/** @typedef {import('coxswain:preview/types@0.2.0').Line} Line */
/** @typedef {import('coxswain:preview/types@0.2.0').Role} Role */
/** @typedef {import('coxswain:preview/types@0.2.0').Count} Count */
/** @typedef {import('coxswain:preview/types@0.2.0').Button} Button */
/** @typedef {import('coxswain:preview/types@0.2.0').Got} Got */
/** @typedef {import('coxswain:preview/types@0.2.0').Chunk} Chunk */

const utf8 = new TextEncoder();
const fromUtf8 = new TextDecoder();

/**
 * `s` cut to at most `max` UTF-8 bytes, at a character's edge (the host counts bytes, not
 * JavaScript's UTF-16 units).
 * @param {string} s
 * @param {number} max
 * @returns {string}
 */
export function clip(s, max) {
  s = String(s);
  // Every UTF-16 unit is at most 3 bytes of UTF-8.
  if (s.length * 3 <= max) return s;
  const b = utf8.encode(s);
  if (b.length <= max) return s;
  let end = max;
  while (end > 0 && (b[end] & 0xc0) === 0x80) end--;
  return fromUtf8.decode(b.subarray(0, end));
}

/**
 * @template T
 * @param {Iterable<T>} v
 * @param {number} max
 * @returns {T[]}
 */
function most(v, max) {
  return Array.from(v).slice(0, max);
}

/** @param {Iterable<string>} v */
function names(v) {
  return most(v, L.MAX_LIST).map((s) => clip(s, L.MAX_NAME));
}

/**
 * An exact count of lines, rows or pages.
 * @param {number | bigint} n
 * @returns {Count}
 */
export function exact(n) {
  return { tag: "exact", val: BigInt(n) };
}

/**
 * At least this many, while the plugin is still counting.
 * @param {number | bigint} n
 * @returns {Count}
 */
export function atLeast(n) {
  return { tag: "at-least", val: BigInt(n) };
}

/**
 * A run of text in a role, cut to its limit.
 * @param {string} text
 * @param {Role} [role]
 * @returns {Span}
 */
export function span(text, role = "plain") {
  return { text: clip(text, L.MAX_SPAN), role };
}

/**
 * A link: `text` that goes to `to` (a web address opens in the user's browser once they agree;
 * anything else comes back as the event `follow`).
 * @param {string} text
 * @param {string} to
 * @returns {Span}
 */
export function link(text, to) {
  return { text: clip(text, L.MAX_SPAN), role: "link", link: clip(to, L.MAX_LINK) };
}

/**
 * A line of plain text.
 * @param {string} text
 * @returns {Line}
 */
export function plain(text) {
  return [span(text)];
}

/**
 * A short text, its lines as written, in all at most 64 KiB and 256 lines.
 * @param {string} text
 * @returns {Block}
 */
export function note(text) {
  // The one rule of every SDK: split at "\n", one trailing empty line dropped, one trailing "\r" per line cut; no text, no lines.
  const lines = clip(text, L.MAX_SPAN).split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return { tag: "note", val: most(lines.map((l) => l.replace(/\r$/, "")), L.MAX_LIST).map(plain) };
}

/**
 * Name and value pairs, each cut to its limit, at most 256.
 * @param {Iterable<[string, string]>} pairs
 * @returns {Block}
 */
export function fields(pairs) {
  return { tag: "fields", val: most(pairs, L.MAX_LIST).map(([n, v]) => ({ name: clip(n, L.MAX_NAME), value: clip(v, L.MAX_SPAN), role: "plain" })) };
}

/**
 * A text block of `lines` lines, fetched as the want `lines`; `language` ("rust", "json") asks
 * Coxswain to highlight it, empty for the plugin's own roles.
 * @param {Count} lines
 * @param {string} [language]
 * @returns {Block}
 */
export function text(lines, language = "") {
  return { tag: "text", val: { lines, language: clip(language, L.MAX_NAME), wrap: false, header: undefined } };
}

/**
 * A table of `columns` and `rows` rows, fetched as the want `rows`; no sort, no query.
 * @param {Iterable<string>} columns
 * @param {Count} rows
 * @returns {Block}
 */
export function table(columns, rows) {
  return { tag: "table", val: { columns: names(columns), rows, sorted: undefined, query: undefined } };
}

/**
 * A tree of `roots` roots with `columns` after the label, fetched as the want `children`.
 * @param {Iterable<string>} columns
 * @param {Count} roots
 * @returns {Block}
 */
export function tree(columns, roots) {
  return { tag: "tree", val: { columns: names(columns).slice(0, L.MAX_TREE_COLUMNS), roots, sorted: undefined } };
}

/** The prefix of the app's own actions, which no plugin's button id may have. */
export const APP = "app:";

/**
 * A button: its id (sent back in the event `press`) and label. Throws on an id the host would
 * refuse: empty, or starting with `app:`.
 * @param {string} id
 * @param {string} label
 * @param {{key?: string, enabled?: boolean, prompt?: string, value?: string, tip?: string}} [more]
 * @returns {Button}
 */
export function button(id, label, more = {}) {
  id = clip(id, L.MAX_NAME);
  if (id === "" || id.startsWith(APP)) throw new RangeError(`a button id may not be empty or start with ${APP}`);
  return { id, label: clip(label, L.MAX_NAME), key: clip(more.key ?? "", L.MAX_NAME), enabled: more.enabled ?? true, prompt: clip(more.prompt ?? "", L.MAX_NAME), value: clip(more.value ?? "", L.MAX_NAME), tip: clip(more.tip ?? "", L.MAX_NAME) };
}

/**
 * A row of buttons, at most 256.
 * @param {Iterable<Button>} b
 * @returns {Block}
 */
export function buttons(b) {
  return { tag: "buttons", val: { buttons: most(b, L.MAX_LIST) } };
}

/**
 * A table row: one line a cell, exactly `columns` of them (cut, or filled with empty cells),
 * each cut to 64 KiB.
 * @param {ArrayLike<string>} cells
 * @param {number} columns
 * @returns {Line[]}
 */
export function rowOf(cells, columns) {
  return Array.from({ length: columns }, (_, i) => plain(cells[i] ?? ""));
}

/**
 * A fetch's answer without marks.
 * @param {Got} got
 * @returns {Chunk}
 */
export function chunk(got) {
  return { got, marks: [], numbers: [] };
}

/**
 * A split of the blocks after it, side by side (`across`) or one above another.
 * @param {boolean} across
 * @returns {Block}
 */
export function split(across) {
  return { tag: "split", val: { across, children: new Uint32Array(), shares: new Uint8Array() } };
}

/**
 * Tabs of the blocks after it.
 * @returns {Block}
 */
export function tabs() {
  return { tag: "tabs", val: { labels: [], children: new Uint32Array(), shown: 0 } };
}

/**
 * A view built block by block: `block` adds one and gives its index; `child` adds one under a
 * container (a split or tabs) at a later index, as the contract wants. Block 0 is the root: with
 * more than one block, make it a container.
 */
export class ViewBuilder {
  /** @type {View} */
  #view;
  /** Container depth of each block added by `child`. */
  #depth = new Map();

  /** @param {string} title */
  constructor(title) {
    this.#view = { title: clip(title, L.MAX_TITLE), blocks: [], focus: undefined, busy: false, ask: undefined, status: "", state: new Uint8Array() };
  }

  /**
   * Adds a block with its id (unique in the session) and revision; its index.
   * @param {number} id
   * @param {number} revision
   * @param {Block} block
   * @returns {number}
   */
  block(id, revision, block) {
    return this.#view.blocks.push({ id, revision, block }) - 1;
  }

  /**
   * Adds a block under the container at `parent` (a split, which then shares its space evenly;
   * or tabs, with the tab's `label`); its index. Adds nothing, and gives undefined, when
   * `parent` is no container or the split has its 8 children already: a block without a parent
   * breaks the view.
   * @param {number} parent
   * @param {string} label
   * @param {number} id
   * @param {number} revision
   * @param {Block} block
   * @returns {number | undefined}
   */
  child(parent, label, id, revision, block) {
    const p = this.#view.blocks[parent]?.block;
    const depth = (this.#depth.get(parent) ?? 0) + 1;
    if (depth > L.MAX_DEPTH) return undefined;
    if (p?.tag === "split" && p.val.children.length < L.MAX_SPLIT) {
      const at = this.block(id, revision, block);
      const n = p.val.children.length + 1;
      p.val.children = Uint32Array.from([...p.val.children, at]);
      p.val.shares = Uint8Array.from({ length: n }, (_, i) => Math.floor(100 / n) + (i < 100 % n ? 1 : 0));
      this.#depth.set(at, depth);
      return at;
    }
    if (p?.tag === "tabs" && p.val.children.length < L.MAX_LIST) {
      const at = this.block(id, revision, block);
      p.val.children = Uint32Array.from([...p.val.children, at]);
      p.val.labels.push(clip(label, L.MAX_NAME));
      this.#depth.set(at, depth);
      return at;
    }
    return undefined;
  }

  /** A line for the status bar. @param {string} s */
  status(s) {
    this.#view.status = clip(s, L.MAX_NAME);
    return this;
  }

  /** Work still going on that changes the view by itself: Coxswain sends the event `tick`. @param {boolean} busy */
  busy(busy) {
    this.#view.busy = busy;
    return this;
  }

  /** What `open` is handed back when Coxswain reopens the session (at most 64 KiB, else none). @param {Uint8Array} state */
  state(state) {
    this.#view.state = state.length <= L.MAX_STATE ? state : new Uint8Array();
    return this;
  }

  /**
   * A question to answer before anything else (at least one option).
   * @param {string} question
   * @param {Iterable<string>} options
   */
  ask(question, options) {
    this.#view.ask = { question: clip(question, L.MAX_NAME), options: names(options) };
    return this;
  }

  /** @returns {View} */
  finish() {
    return this.#view;
  }
}
