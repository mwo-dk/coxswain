// Write a Coxswain plugin in JavaScript. A plugin previews a file format Coxswain does not read
// itself: Coxswain opens a session on the file when its preview opens, the plugin answers with a
// view (blocks Coxswain draws in both apps), and each thing the user does is an event the plugin
// answers with the next view. Large blocks are never sent whole: a view says how many lines or
// rows there are, and Coxswain fetches what is on screen.
//
// A plugin extends `Plugin`, and its main module exports `preview = exportPlugin(MyPlugin)`;
// `jco componentize` makes the component from it against wit/preview.wit. A plugin that also
// reads on threads extends `Parallel` and exports `parallel = exportParallel(...)` too, and one whose
// sessions switch their kind of view (`switch()`) exports `switching = exportSwitching(preview)`;
// both build against the world `switcher-threads` (or `previewer-threads`, `switcher`) of wit/world.wit.
/// <reference path="../types/preview.d.ts" />
import { read, size } from "coxswain:preview/host@0.2.0";
import * as limits from "./limits.js";
import { clip } from "./view.js";

export * from "./view.js";
export { limits };

/** @typedef {import('coxswain:preview/types@0.2.0').Offer} Offer */
/** @typedef {import('coxswain:preview/types@0.2.0').Kind} Kind */
/** @typedef {import('coxswain:preview/types@0.2.0').View} View */
/** @typedef {import('coxswain:preview/types@0.2.0').Event} Event */
/** @typedef {import('coxswain:preview/types@0.2.0').Next} Next */
/** @typedef {import('coxswain:preview/types@0.2.0').Want} Want */
/** @typedef {import('coxswain:preview/types@0.2.0').Proposal} Proposal */

/**
 * The answer to an event: `Reply.View` (the view changed: Coxswain is sent `view()`),
 * `Reply.Same`, or one made by `Reply.propose`, `Reply.pickFile` or `Reply.message`.
 * @typedef {{tag: 'view'} | {tag: 'same'} | {tag: 'propose', val: Proposal} | {tag: 'pick-file', val: string} | {tag: 'reply', val: string}} Reply
 */
export const Reply = Object.freeze({
  /** @type {Reply} The view changed. */
  View: Object.freeze({ tag: "view" }),
  /** @type {Reply} Nothing changed. */
  Same: Object.freeze({ tag: "same" }),
  /** A change to file 0, which Coxswain shows, asks about and saves (manifest `edits = true`). @param {Proposal} p @returns {Reply} */
  propose: (p) => ({ tag: "propose", val: { ...p, summary: clip(p.summary, limits.MAX_NAME) } }),
  /** Ask the user for another file, with this prompt; it comes as the event `picked`. @param {string} prompt @returns {Reply} */
  pickFile: (prompt) => ({ tag: "pick-file", val: clip(prompt, limits.MAX_NAME) }),
  /** A message to the sealed web view. @param {string} m @returns {Reply} */
  message: (m) => ({ tag: "reply", val: clip(m, limits.MAX_MESSAGE) }),
});

/**
 * What a plugin extends: one object of it is one session on a file, alive while its preview is
 * open. Coxswain calls the static `open` when the preview opens (and again, with the last view's
 * `state`, when it reopens a session it stopped while idle), then `view()` for what to draw, and
 * `event()` for each user event. A thrown string (or Error) is a short message for the user;
 * the session goes on.
 */
export class Plugin {
  /**
   * Opens file 0 (`File.input()`) for `offer`'s app. `kind` is the id of the manifest's
   * `[[reads]]` entry the file matched; `state` the last view's state on a reopen.
   * @param {string} kind
   * @param {Offer} offer
   * @param {Uint8Array | undefined} state
   * @returns {Plugin}
   */
  static open(kind, offer, state) {
    throw "the plugin has no static open";
  }

  /**
   * Opens file 0 for its text only, for Find and Ask: by default as for a preview in the
   * terminal app.
   * @param {string} kind
   * @returns {Plugin}
   */
  static openText(kind) {
    return this.open(kind, { app: "terminal", kinds: ["blocks"], language: "en", width: 80, height: 24 }, undefined);
  }

  /**
   * The kind of view this session gives, one of `offer.kinds` and of the manifest's `kinds`: by
   * default blocks.
   * @param {Offer} offer
   * @returns {Kind}
   */
  kind(offer) {
    return "blocks";
  }

  /**
   * The view now. Called after `open` and after each event answered with `Reply.View`.
   * @returns {View}
   */
  view() {
    throw "the plugin has no view";
  }

  /**
   * A user event: by default nothing changes.
   * @param {Event} event
   * @returns {Reply}
   */
  event(event) {
    return Reply.Same;
  }

  /**
   * Part of a large block the view named (its id and revision): what is on screen. Throw
   * "stale" for a revision the block no longer has.
   * @param {number} block
   * @param {number} revision
   * @param {Want} want
   * @returns {import('coxswain:preview/types@0.2.0').Chunk}
   */
  fetch(block, revision, want) {
    throw "nothing to fetch";
  }

  /**
   * Text for Find and Ask from `cursor` (0n at the start), at most 1 MiB a call: the text and
   * the next cursor, undefined at the end. By default none.
   * @param {bigint} cursor
   * @returns {[string, bigint | undefined]}
   */
  text(cursor) {
    return ["", undefined];
  }

  /**
   * A kind of view to change to, asked after each event answered with `Reply.View`: the other one
   * the app offered (`"web"` to `"blocks"`, or back). Coxswain is then sent `view()` as the new
   * kind's view. Refused, the view kept, for the kind shown or one not in the offer's `kinds` or
   * the manifest's: change the plugin's own kind only to one the offer holds. By default none: the
   * kind stays. Needs the component built for the world `switcher` and `exportSwitching`.
   * @returns {Kind | undefined}
   */
  switch() {
    return undefined;
  }

  /**
   * Bytes of the last proposal from `offset`, at most `length`.
   * @param {bigint} offset
   * @param {number} length
   * @returns {Uint8Array}
   */
  proposed(offset, length) {
    throw "nothing proposed";
  }

  /**
   * What the user decided about the last proposal.
   * @param {boolean} saved
   * @returns {Reply}
   */
  decided(saved) {
    return Reply.Same;
  }
}

/**
 * Runs `f`; what it throws becomes the contract's error, a string of at most 1 KiB.
 * @template T
 * @param {() => T} f
 * @returns {T}
 */
function guard(f) {
  try {
    return f();
  } catch (e) {
    const m = typeof e === "string" ? e : (e?.payload ?? e?.message ?? String(e));
    throw clip(typeof m === "string" ? m : String(m), limits.MAX_ERROR);
  }
}

/**
 * The `preview` interface's export over a plugin class: export it from the main module as
 * `export const preview = exportPlugin(MyPlugin);`.
 * @param {typeof Plugin} P
 */
export function exportPlugin(P) {
  /** @param {Plugin} p @param {Reply} r @returns {Next} */
  const next = (p, r) => {
    if (r.tag !== "view") return r;
    const kind = p.switch();
    return kind ? { tag: "switch", val: kind } : { tag: "view", val: p.view() };
  };

  class Session {
    /** @type {Plugin} */
    #p;
    /** @param {Plugin} p */
    constructor(p) {
      this.#p = p;
    }
    /** @param {string} kind @param {Offer} offer @param {Uint8Array | undefined} state @returns {[Session, Kind, View]} */
    static open(kind, offer, state) {
      return guard(() => {
        const p = P.open(kind, offer, state);
        return [new Session(p), p.kind(offer), p.view()];
      });
    }
    /** The session's view, for `switching.switched`. @param {Session} s @returns {View} */
    static viewOf(s) {
      return guard(() => s.#p.view());
    }
    /** @param {string} kind */
    static openText(kind) {
      return guard(() => new Session(P.openText(kind)));
    }
    /** @param {Event} event @returns {Next} */
    event(event) {
      return guard(() => next(this.#p, this.#p.event(event)));
    }
    /** @param {number} block @param {number} revision @param {Want} want */
    fetch(block, revision, want) {
      return guard(() => this.#p.fetch(block, revision, want));
    }
    /** @param {bigint} cursor @returns {[string, bigint | undefined]} */
    text(cursor) {
      return guard(() => {
        const [t, n] = this.#p.text(cursor);
        // Never cut: what is cut would be lost from Find and Ask with the cursor moving on.
        if (new TextEncoder().encode(t).length > limits.MAX_CHUNK) throw new Error(`text of more than ${limits.MAX_CHUNK} bytes in one call: give it by cursor`);
        return [t, n === undefined || n === null ? undefined : BigInt(n)];
      });
    }
    /** @param {bigint} offset @param {number} length */
    proposed(offset, length) {
      return guard(() => this.#p.proposed(offset, Math.min(length, limits.MAX_CHUNK)));
    }
    /** @param {boolean} saved @returns {Next} */
    decided(saved) {
      return guard(() => next(this.#p, this.#p.decided(saved)));
    }
  }
  return { Session };
}

/**
 * What a plugin also implements to have Find and Ask read a large file on several threads
 * (`parallel.wit`): Coxswain calls the static `split` once, then `work` on each chunk, a few at
 * a time, each in a sealed instance of its own (its own memory: nothing kept in a module variable
 * is seen by the others), and joins the chunks' texts in their order. Without it, or when `split`
 * gives fewer than two chunks, the text comes from `Plugin.openText` and `text`. Build the
 * component against the world `previewer-threads` (`wit/world.wit`) and export
 * `export const parallel = exportParallel(MyParallel);`.
 */
export class Parallel {
  /**
   * File 0 (`File.input()`) cut into at most `parts` chunks, each `[offset, length]` in bytes: at
   * least a byte each, in order, not overlapping, within the file.
   * @param {string} kind
   * @param {number} parts
   * @returns {Array<[number | bigint, number | bigint]>}
   */
  static split(kind, parts) {
    throw "the plugin has no static split";
  }

  /**
   * The text of the chunk at `offset`, `length` bytes long, from `cursor` (0n at the chunk's
   * start), at most 1 MiB a call: the text and the next cursor, undefined at the chunk's end.
   * @param {string} kind
   * @param {bigint} offset
   * @param {bigint} length
   * @param {bigint} cursor
   * @returns {[string, bigint | number | undefined]}
   */
  static work(kind, offset, length, cursor) {
    throw "the plugin has no static work";
  }
}

/**
 * The `parallel` interface's export over a class: `export const parallel = exportParallel(MyParallel);`.
 * @param {typeof Parallel} P
 */
export function exportParallel(P) {
  return {
    /** @param {string} kind @param {number} parts @returns {Array<[bigint, bigint]>} */
    split(kind, parts) {
      return guard(() => P.split(kind, parts).slice(0, parts).map(([o, l]) => [BigInt(o), BigInt(l)]));
    },
    /** @param {string} kind @param {bigint} offset @param {bigint} length @param {bigint} cursor @returns {[string, bigint | undefined]} */
    work(kind, offset, length, cursor) {
      return guard(() => {
        const [t, n] = P.work(kind, offset, length, cursor);
        // Never cut, as for `Plugin.text`.
        if (new TextEncoder().encode(t).length > limits.MAX_CHUNK) throw new Error(`text of more than ${limits.MAX_CHUNK} bytes in one call: give it by cursor`);
        return [t, n === undefined || n === null ? undefined : BigInt(n)];
      });
    },
  };
}

/**
 * The `switching` interface's export, for a plugin whose `switch()` names a kind: `export const
 * switching = exportSwitching(preview);` beside `preview`, built against the world `switcher`.
 * @param {{Session: {viewOf(s: unknown): View}}} preview what `exportPlugin` made
 */
export function exportSwitching(preview) {
  return {
    /** @param {unknown} session @param {Kind} kind @returns {View} */
    switched(session, kind) {
      return preview.Session.viewOf(session);
    },
  };
}

/**
 * A file Coxswain handed in: read-only, by number. `File.input()` is the file asked about;
 * `File.companion(n)` its companions, in the order the manifest's `companions` names them;
 * `File.open(n)` any number, a file the user picked for the session included. Reads go to the
 * host at most 1 MiB at a time.
 */
export class File {
  /** @param {number} number @param {bigint} size */
  constructor(number, size) {
    /** Its number, as a `bytes`, `media` or `web` block names it. */
    this.number = number;
    /** Its size in bytes. */
    this.size = size;
  }

  /** The file the plugin is asked to preview. @returns {File} */
  static input() {
    const f = File.open(0);
    if (!f) throw new Error("the file is not there");
    return f;
  }

  /** Companion `n` (1 for the first the manifest names); undefined when it is not there. @param {number} n */
  static companion(n) {
    return n > 0 ? File.open(n) : undefined;
  }

  /** File `number`; undefined when the plugin was handed no such file. @param {number} number */
  static open(number) {
    const s = size(number);
    return s === undefined ? undefined : new File(number, s);
  }

  /**
   * Up to `length` bytes from `offset` (at most 1 MiB are asked for at once): fewer at the end,
   * none past it.
   * @param {number | bigint} offset
   * @param {number} length
   * @returns {Uint8Array}
   */
  readAt(offset, length) {
    return read(this.number, BigInt(offset), Math.min(length, limits.MAX_READ)) ?? new Uint8Array();
  }

  /**
   * All its bytes, read 1 MiB at a time, or the first `max` of them (64 MiB by default: the
   * whole file is allocated at once, so a larger file asks for a larger `max` knowingly).
   * @param {number} [max]
   * @returns {Uint8Array}
   */
  bytes(max = 64 * 1024 * 1024) {
    const want = Math.min(Number(this.size), max);
    const out = new Uint8Array(want);
    let at = 0;
    while (at < want) {
      const got = this.readAt(at, Math.min(want - at, limits.MAX_READ));
      if (got.length === 0) break;
      out.set(got.subarray(0, want - at), at);
      at += got.length;
    }
    return out.subarray(0, at);
  }

  /**
   * Its bytes as UTF-8 text (a bad sequence becomes U+FFFD), or the first `max` bytes' worth (64 MiB by default).
   * @param {number} [max]
   * @returns {string}
   */
  text(max) {
    return new TextDecoder().decode(this.bytes(max));
  }
}
