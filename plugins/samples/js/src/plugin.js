// A Coxswain plugin in JavaScript: CSV and TSV files as a table whose rows Coxswain fetches as the
// user scrolls, with a Reverse button that turns the rows round, and the rows' text for Find and
// Ask. Cells are split at every separator; quoted cells are not handled, to keep the sample short. It
// also reads on threads (`Parallel`): Find and Ask get a large file as chunks of whole lines.
import { File, Parallel, Plugin, Reply, ViewBuilder, button, buttons, chunk, exact, exportParallel, exportPlugin, exportSwitching, limits, rowOf, split, table } from "coxswain-plugin";

const TABLE = 1;
const BUTTONS = 2;

class Csv extends Plugin {
  /** @param {string} kind the `[[reads]]` id: "csv" or "tsv" */
  static open(kind) {
    const lines = File.input().text().split(/\r?\n/);
    while (lines.length && lines[lines.length - 1] === "") lines.pop();
    if (!lines.length) throw "an empty file";
    const sep = kind === "tsv" ? "\t" : ",";
    const [head, ...rest] = lines.map((l) => l.split(sep));
    return new Csv(head, rest);
  }

  /** @param {string[]} columns @param {string[][]} rows */
  constructor(columns, rows) {
    super();
    this.columns = columns;
    this.rows = rows;
    this.reversed = false;
    this.switchTo = undefined;
  }

  // The table's revision: what Coxswain fetched for one order is dropped for the other.
  get revision() {
    return this.reversed ? 1 : 0;
  }

  view() {
    const v = new ViewBuilder("CSV");
    const root = v.block(0, 0, split(false));
    v.child(root, "", TABLE, this.revision, table(this.columns, exact(this.rows.length)));
    v.child(root, "", BUTTONS, 0, buttons([button("reverse", this.reversed ? "File order" : "Reverse", { key: "r" }), button("web", "Web view")]));
    v.status(`${this.rows.length} rows, ${this.columns.length} columns`);
    return v.finish();
  }

  event(e) {
    if (e.tag === "press" && e.val[0] === "web") {
      // Asks to switch to the web view: this plugin has none, so Coxswain refuses it and keeps the
      // table (a sample of `switch()`, which a plugin with both kinds answers).
      this.switchTo = "web";
      return Reply.View;
    }
    if (e.tag !== "press" || e.val[0] !== "reverse") return Reply.Same;
    this.reversed = !this.reversed;
    return Reply.View;
  }

  switch() {
    const k = this.switchTo;
    this.switchTo = undefined;
    return k;
  }

  fetch(block, revision, want) {
    if (block !== TABLE || want.tag !== "rows") throw "nothing to fetch";
    if (revision !== this.revision) throw "stale";
    const n = this.rows.length;
    const start = Math.min(Number(want.val.start), n);
    const end = Math.min(Number(want.val.end), n, start + limits.MAX_FETCH_ROWS);
    const rows = [];
    for (let i = start; i < end; i++) {
      rows.push(rowOf(this.rows[this.reversed ? n - 1 - i : i], this.columns.length));
    }
    return chunk({ tag: "rows", val: rows });
  }

  // The rows as lines of text, about 256 KiB a call; the cursor is the next row's number.
  text(cursor) {
    let i = Number(cursor);
    let t = i === 0 ? this.columns.join("\t") + "\n" : "";
    while (i < this.rows.length && t.length < 256 * 1024) t += this.rows[i++].join("\t") + "\n";
    return [t, i < this.rows.length ? BigInt(i) : undefined];
  }
}

export const preview = exportPlugin(Csv);

// Text for Find and Ask on threads: file 0 cut after line ends, each chunk's lines as rows.
class Lines extends Parallel {
  static split(kind, parts) {
    const f = File.input();
    const size = Number(f.size);
    const cuts = [0];
    for (let i = 1; i < parts; i++) {
      let at = Math.max(Math.floor((size * i) / parts), cuts[cuts.length - 1]);
      // On to the end of the line the cut falls in.
      while (at < size) {
        const got = f.readAt(at, 4096);
        const end = got.indexOf(10);
        if (end >= 0 || !got.length) {
          at += end >= 0 ? end + 1 : got.length;
          break;
        }
        at += got.length;
      }
      if (cuts[cuts.length - 1] < at && at < size) cuts.push(at);
    }
    cuts.push(size);
    return cuts.slice(1).map((end, i) => [cuts[i], end - cuts[i]]).filter(([, n]) => n > 0);
  }

  static work(kind, offset, length, cursor) {
    // The chunk from `cursor` on, up to 256 KiB a call, cut after its last line end.
    const want = Math.min(Number(length - cursor), 256 * 1024);
    let data = File.input().readAt(offset + cursor, want);
    if (cursor + BigInt(want) < length && data.includes(10)) data = data.subarray(0, data.lastIndexOf(10) + 1);
    const sep = kind === "tsv" ? "\t" : ",";
    const text = new TextDecoder().decode(data).split("\n").filter((l, i, a) => i < a.length - 1 || l).map((l) => l.replace(/\r$/, "").split(sep).join("\t") + "\n").join("");
    const end = cursor + BigInt(data.length);
    return [text, end < length && data.length ? end : undefined];
  }
}

export const parallel = exportParallel(Lines);
export const switching = exportSwitching(preview);
