// Rich previews. Each heavy library is imported the first time a file needs it, so none of
// them cost anything at startup. Everything here renders untrusted file content, so every
// HTML result goes through DOMPurify before it reaches the DOM.

import { highlight } from "./hl.js";
import { convertFileSrc } from "./lib.js";
import { t } from "./i18n.svelte.js";
import { clean, setTexts } from "./docs-render.js";

export { clean };
// The manual renders Markdown (with Mermaid) on the app's page.
export { renderMarkdown } from "./docs-render.js";
setTexts({ get not_built() { return t("modules.not_built"); } });

/** A library of a module left out of this web build (vite.config.js): behind its module's
 *  `__MODULE_<ID>__`, so the bundle leaves it out. */
const notBuilt = () => Promise.reject(new Error(t("modules.not_built")));

/** File bytes through the asset protocol; refuses files too big to preview. */
export async function bytes(path, max = 25 * 1024 * 1024, inside = false) {
  // A file inside an archive comes from memory, as it is unpacked (`asset.rs`, at most 64 MB).
  // `inside`: true, or the query the preview asks with (`?inside&try=n`, after a password).
  const url = convertFileSrc(path) + (inside === true ? "?inside" : inside || "");
  // The size first, so a file too big is never read.
  const head = await fetch(url, { method: "HEAD" });
  if (!head.ok) throw new Error(`${head.status} ${head.statusText}`);
  if (Number(head.headers.get("content-length")) > max) throw new Error(t("render.too_large"));
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${r.status} ${r.statusText}`);
  if (Number(r.headers.get("content-length")) > max) throw new Error(t("render.too_large"));
  return r.arrayBuffer();
}

// ------------------------------------------------------------ markdown, math, mermaid

export { highlight };

/** Highlighting on a worker, for a file's text or diff: a big one takes the page's thread for
 *  hundreds of milliseconds. A newer call drops the one still running (it resolves to null),
 *  so moving on from a big file costs nothing. Null too when the worker fails. */
let hlWorker = null;
let hlPending = null;
export function highlightOff(src, lang) {
  if (hlPending) {
    hlWorker.terminate();
    hlWorker = null;
    hlPending(null);
  }
  hlWorker ??= new Worker(new URL("./hl.worker.js", import.meta.url), { type: "module" });
  return new Promise((resolve) => {
    const done = (v) => {
      hlPending = null;
      resolve(v);
    };
    hlPending = resolve;
    hlWorker.onmessage = (ev) => done(ev.data);
    hlWorker.onerror = () => done(null);
    hlWorker.postMessage([src, lang]);
  });
}

// ------------------------------------------------------------ fonts

let fontSeq = 0;
/** Load a font file (`inside`: one inside an archive, from memory) under a fresh family name: that name, and the face, which the preview
 *  that loaded it removes from `document.fonts` when it shows something else. */
export async function loadFont(path, inside = false) {
  const family = `coxswain-preview-${++fontSeq}`;
  const face = new FontFace(family, `url("${convertFileSrc(path)}${inside === true ? "?inside" : inside || ""}")`);
  document.fonts.add(await face.load());
  return { family, face };
}

// ------------------------------------------------------------ Graphviz, AsciiDoc, Parquet

/** The names of a draw.io diagram's pages, in order; "" for one without a name. */
export function drawioPages(xml) {
  const doc = new DOMParser().parseFromString(xml, "text/xml");
  return [...doc.getElementsByTagName("diagram")].map((d) => d.getAttribute("name") ?? "");
}

/** A Parquet file: its column schema, row count and the first 200 rows as a table. */
export async function readParquet(path, inside = false) {
  const [{ parquetMetadata, parquetReadObjects }, { compressors }] = await (__MODULE_DATA__ ? Promise.all([import("hyparquet"), import("hyparquet-compressors")]) : notBuilt());
  const file = await bytes(path, 500 * 1024 * 1024, inside);
  const meta = parquetMetadata(file);
  const objs = await parquetReadObjects({ file, rowEnd: 200, compressors });
  const cols = objs.length ? Object.keys(objs[0]) : meta.schema.slice(1).map((s) => s.name);
  const cell = (v) => (v === null || v === undefined ? "" : typeof v === "object" ? JSON.stringify(v, (_, x) => (typeof x === "bigint" ? x.toString() : x)) : String(v));
  const schema = meta.schema.slice(1).map((s) => [s.name, s.type ?? "group", s.repetition_type ?? ""]);
  return { rows: Number(meta.num_rows), schema, table: [cols, ...objs.map((o) => cols.map((c) => cell(o[c])))] };
}
