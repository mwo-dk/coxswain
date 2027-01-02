// Grid tiles whose picture the backend makes (a video's frame, an old picture, a GPX map, a
// draw.io page): asked for only for the tiles in view once scrolling has settled, as one batch
// that the next one supersedes, so holding PageDown through 3,000 videos starts no job for the
// tiles passed on the way.

/** Milliseconds without scrolling before the tiles in view are asked for. */
export const SETTLE = 150;
/** What the backend says of a job of an older batch whose turn came after a newer one
 *  (`convert::SUPERSEDED`): nothing made, asked for again when its tile is in view. */
export const SUPERSEDED = "superseded";

let lanes = 0;

/**
 * The thumbnails of one grid. `ask(cmd, args)` is `invoke`; `known` (a Map, or a SvelteMap so
 * the tiles redraw) gets each tile's file, or null where none can be made.
 */
export class Thumbs {
  // The window's timers in functions of their own: called as this object's methods, a browser
  // throws ("Can only call Window.clearTimeout on instances of Window").
  constructor(ask, known, { settle = SETTLE, setTimer = (f, ms) => setTimeout(f, ms), clearTimer = (id) => clearTimeout(id) } = {}) {
    Object.assign(this, { ask, known, settle, setTimer, clearTimer });
    /** This grid's own numbering of its batches, apart from another grid's. */
    this.lane = ++lanes;
    this.gen = 0;
    this.timer = null;
    /** Jobs asked for and not answered yet, with the batch each was last asked in. */
    this.pending = new Map();
  }

  /** The tiles in view are `jobs` (`{ key, cmd, args, pick }`, as `thumbJob` makes them):
   *  asked for once they stay so. */
  want(jobs) {
    this.clearTimer(this.timer);
    this.timer = this.setTimer(() => this.batch(jobs), this.settle);
  }

  /** No more asking: the grid is gone. */
  stop() {
    this.clearTimer(this.timer);
  }

  batch(jobs) {
    const gen = ++this.gen;
    for (const { key, cmd, args, pick } of jobs) {
      // Known, or still being made by a job no batch can supersede: not asked again. A
      // media_thumbnail job of an older batch is asked again in this one, which supersedes it.
      if (this.known.has(key) || (cmd !== "media_thumbnail" && this.pending.has(key))) continue;
      this.pending.set(key, gen);
      const extra = cmd === "media_thumbnail" ? { lane: this.lane, round: gen } : {};
      Promise.resolve(this.ask(cmd, { ...args, ...extra })).then(
        (r) => this.answer(key, gen, (pick ? pick(r) : r) ?? null),
        (err) => this.answer(key, gen, String(err) === SUPERSEDED ? undefined : null),
      );
    }
  }

  answer(key, gen, file) {
    if (file !== undefined) {
      this.known.set(key, file);
      this.pending.delete(key);
    } else if (this.pending.get(key) === gen) {
      this.pending.delete(key);
    }
  }
}

/** The job that makes tile `e`'s picture, of the kind `kind` (`previewKind`); none for a tile
 *  that shows itself or its icon. `tool` is `MEDIA_TOOL[kind]`, `drawio` whether draw.io's
 *  exports are on. */
export function thumbJob(e, kind, tool, drawio) {
  if (e.online || e.is_dir) return null;
  const key = (cmd) => `${cmd}\0${e.path}\0${e.modified ?? ""}\0${e.size ?? ""}`;
  const job = (cmd, args, pick) => ({ key: key(cmd), cmd, args, pick });
  // An old picture's answer is its PNG with its facts: the PNG is kept.
  if (kind === "picture") return job("old_picture", { path: e.path, page: 0, side: 256 }, (r) => r?.file);
  if (kind === "gpx") return job("gpx_map", { path: e.path });
  if (tool && !kind.startsWith("audio")) return job("media_thumbnail", { path: e.path, tool });
  if (kind === "drawio" && drawio && !/\.(svg|png)$/i.test(e.name)) return job("drawio_thumbnail", { path: e.path });
  return null;
}
