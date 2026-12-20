// A Coxswain plugin in JavaScript: CSV and TSV files as a table whose rows Coxswain fetches as the
// user scrolls, with a Reverse button that turns the rows round, and the rows' text for Find and
// Ask. Cells are split at every separator; quoted cells are not handled, to keep the sample short.
import { File, Plugin, Reply, ViewBuilder, button, buttons, chunk, exact, exportPlugin, limits, rowOf, split, table } from "coxswain-plugin";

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
  }

  // The table's revision: what Coxswain fetched for one order is dropped for the other.
  get revision() {
    return this.reversed ? 1 : 0;
  }

  view() {
    const v = new ViewBuilder("CSV");
    const root = v.block(0, 0, split(false));
    v.child(root, "", TABLE, this.revision, table(this.columns, exact(this.rows.length)));
    v.child(root, "", BUTTONS, 0, buttons([button("reverse", this.reversed ? "File order" : "Reverse", { key: "r" })]));
    v.status(`${this.rows.length} rows, ${this.columns.length} columns`);
    return v.finish();
  }

  event(e) {
    if (e.tag !== "press" || e.val[0] !== "reverse") return Reply.Same;
    this.reversed = !this.reversed;
    return Reply.View;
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
