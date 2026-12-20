// The renderers of documents, for the app's own page (the manual) and for the sealed documents
// viewer (gui/sealed/docs, docs/previews/documents.md): Markdown with math and Mermaid,
// Graphviz, AsciiDoc, Word, notebooks and slide decks. Nothing here calls the app: the viewer
// runs in a frame with no origin and no app API, so what a renderer needs from outside comes in
// as an argument. Everything here renders untrusted file content, so every HTML result goes
// through DOMPurify before it reaches the DOM. Each heavy library is imported the first time a
// file needs it.

import { marked } from "marked";
import DOMPurify from "dompurify";
import { highlight } from "./hl.js";
import { countFormula, limitFormulas, newDocument } from "./formula-limit.js";
import { quickSearch } from "./formula-search.js";

/** The texts the renderers say, in the user's language: set by the page (`setTexts`). */
let texts = { not_built: "This module is not in this build." };
/** Kept as given, so a getter in it follows the language. */
export const setTexts = (t) => (texts = t);

/** A library of a module left out of this web build (vite.config.js): each import below sits
 *  behind its module's `__MODULE_<ID>__`, false then, so the bundle leaves it out. */
const notBuilt = () => Promise.reject(new Error(texts.not_built));

/** Sanitized HTML. No `<style>`: a file's style sheet would restyle the whole window. `styles`
 *  keeps them for a diagram's own SVG (Mermaid scopes its rules to the diagram's id) and for HTML
 *  whose every piece is sanitized already. `forms: false` takes forms and their fields out too. */
export const clean = (html, { styles = false, forms = true } = {}) =>
  DOMPurify.sanitize(html, { USE_PROFILES: { html: true, svg: true, svgFilters: true, mathMl: true }, FORBID_TAGS: [...(styles ? [] : ["style"]), ...(forms ? [] : ["form", "input", "button", "select", "textarea"])] });
/** Text as base64 of its UTF-8, a piece at a time (a large diagram would overflow the call). */
const base64 = (s) => {
  const u = new TextEncoder().encode(s);
  let bin = "";
  for (let i = 0; i < u.length; i += 0x8000) bin += String.fromCharCode(...u.subarray(i, i + 0x8000));
  return btoa(bin);
};
export const escape = (s) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

// ------------------------------------------------------------ markdown, math, mermaid

let katexReady;
/** KaTeX for a document's formulas, Mermaid's labels too, with what their own commands bring
 *  bounded. Nothing of it changes how Ask's are drawn: they define none (`DEFINES`). */
const boundKatex = () => (katexReady ??= import("katex").then(({ default: katex }) => limitFormulas(katex, DEFINES)));

let mathReady;
function withMath() {
  mathReady ??= Promise.all([import("marked-katex-extension"), boundKatex(), import("katex/dist/katex.min.css")]).then(([k]) => {
    const extensions = quickSearch(k.default({ throwOnError: false, nonStandard: true }).extensions);
    marked.use({ extensions: extensions.map((e) => ({ ...e, renderer: (token) => drawnOrSource(e, token) })) });
  });
  return mathReady;
}
/** A formula drawn. One too long, or nested so deep that the browser gives up, shows its source, as
 *  KaTeX shows one with a mistake; the rest of the page is drawn. */
function drawnOrSource(extension, token) {
  try {
    countFormula(token.text);
    return extension.renderer(token);
  } catch (e) {
    return `<span class="katex-error" title="${escape(String(e))}" style="color:#cc0000">${escape(token.text)}</span>`;
  }
}

/** What a formula of an answer of Ask must not hold after KaTeX drew it: anything that loads or
 *  leads somewhere. KaTeX makes none of it (`trust: false`); this holds should that change. */
const FORMULA = {
  USE_PROFILES: { html: true, svg: true, mathMl: true },
  FORBID_TAGS: ["style", "img", "image", "picture", "source", "video", "audio", "a", "use", "input", "form", "filter", "feimage"],
  FORBID_ATTR: ["src", "srcset", "href", "xlink:href", "poster", "background", "action"],
};
/** How KaTeX reads one: no `\includegraphics`, `\href` or `\html…`, no endless macro, no size
 *  that covers the window. */
const FORMULA_OPTIONS = { throwOnError: true, trust: false, strict: "ignore", maxSize: 20, maxExpand: 1000 };
/** A formula that defines a command: `maxExpand` counts uses of one, not how much each brings, so
 *  `\def\a{xxx…}\a\a…` of a few KB holds the window for minutes. KaTeX's own commands with `@` can
 *  do the same (`\bra@ket`, `\df@tag`). None of KaTeX's other commands multiplies what it is given
 *  (`answer.test.js` looks for new ones that define). */
const DEFINES = /\\(?:(?:[egx]?def|let|futurelet|global|long|(?:new|renew|provide)command)(?![a-zA-Z])|[a-zA-Z]*@)/;
let formulaReady;
/** Loads KaTeX, for `(tex, display) => sanitized HTML`; null for one KaTeX cannot read. */
export function formulas() {
  formulaReady ??= Promise.all([import("katex"), import("katex/dist/katex.min.css")]).then(([{ default: katex }]) => {
    // Kept: an answer being written shows its last paragraph anew for each piece.
    const drawn = new Map();
    return (tex, displayMode) => {
      const key = `${displayMode}${tex}`;
      if (!drawn.has(key)) {
        if (drawn.size >= 500) drawn.clear();
        let html = null;
        try {
          if (DEFINES.test(tex)) throw new Error("defines a command");
          html = DOMPurify.sanitize(katex.renderToString(tex, { ...FORMULA_OPTIONS, displayMode }), FORMULA);
        } catch {
          // Shown as its source.
        }
        drawn.set(key, html);
      }
      return drawn.get(key);
    };
  });
  return formulaReady;
}

/** What a formula of an answer of Ask must not hold after KaTeX drew it: anything that loads or
 *  leads somewhere. KaTeX makes none of it (`trust: false`); this holds should that change. */
const FORMULA = {
  USE_PROFILES: { html: true, svg: true, mathMl: true },
  FORBID_TAGS: ["style", "img", "image", "picture", "source", "video", "audio", "a", "use", "input", "form", "filter", "feimage"],
  FORBID_ATTR: ["src", "srcset", "href", "xlink:href", "poster", "background", "action"],
};
/** How KaTeX reads one: no `\includegraphics`, `\href` or `\html…`, no endless macro, no size
 *  that covers the window. */
const FORMULA_OPTIONS = { throwOnError: true, trust: false, strict: "ignore", maxSize: 20, maxExpand: 1000 };
/** A formula that defines a command: `maxExpand` counts uses of one, not how much each brings, so
 *  `\def\a{xxx…}\a\a…` of a few KB holds the window for minutes. KaTeX's own commands with `@` can
 *  do the same (`\bra@ket`, `\df@tag`). None of KaTeX's other commands multiplies what it is given
 *  (`answer.test.js` looks for new ones that define). */
const DEFINES = /\\(?:(?:[egx]?def|let|futurelet|global|long|(?:new|renew|provide)command)(?![a-zA-Z])|[a-zA-Z]*@)/;
let formulaReady;
/** Loads KaTeX, for `(tex, display) => sanitized HTML`; null for one KaTeX cannot read. */
export function formulas() {
  formulaReady ??= Promise.all([import("katex"), import("katex/dist/katex.min.css")]).then(([{ default: katex }]) => {
    // Kept: an answer being written shows its last paragraph anew for each piece.
    const drawn = new Map();
    return (tex, displayMode) => {
      const key = `${displayMode}${tex}`;
      if (!drawn.has(key)) {
        if (drawn.size >= 500) drawn.clear();
        let html = null;
        try {
          if (DEFINES.test(tex)) throw new Error("defines a command");
          html = DOMPurify.sanitize(katex.renderToString(tex, { ...FORMULA_OPTIONS, displayMode }), FORMULA);
        } catch {
          // Shown as its source.
        }
        drawn.set(key, html);
      }
      return drawn.get(key);
    };
  });
  return formulaReady;
}

let mermaidReady;
let mermaidSeq = 0;
async function mermaid() {
  mermaidReady ??= __MODULE_DIAGRAMS__ ? Promise.all([import("mermaid"), boundKatex()]).then(([{ default: m }]) => m) : notBuilt();
  const m = await mermaidReady;
  // Plain SVG text labels (no foreignObject HTML), so the sanitizer keeps them intact.
  // The diagram takes the theme's own colours, so it is green in Cyber and grey in Windows 95.
  const css = getComputedStyle(document.documentElement);
  const v = (name, fallback) => css.getPropertyValue(name).trim() || fallback;
  const dark = css.colorScheme === "dark";
  const [bg, fg, box, line] = [v("--panel-bg", dark ? "#1e1f22" : "#ffffff"), v("--panel-fg", dark ? "#dcdde1" : "#1f2328"), v("--status-bg", dark ? "#2b2d31" : "#f3f4f6"), v("--border-fg", "#808080")];
  m.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "base",
    themeVariables: {
      darkMode: dark,
      background: bg,
      primaryColor: box,
      primaryTextColor: fg,
      primaryBorderColor: fg,
      secondaryColor: box,
      tertiaryColor: bg,
      lineColor: fg,
      textColor: fg,
      mainBkg: box,
      nodeBorder: fg,
      clusterBkg: bg,
      clusterBorder: line,
      edgeLabelBackground: bg,
      actorBkg: box,
      actorBorder: fg,
      actorTextColor: fg,
      signalColor: fg,
      signalTextColor: fg,
      labelBoxBkgColor: box,
      labelTextColor: fg,
      noteBkgColor: box,
      noteTextColor: fg,
      noteBorderColor: line,
      fontFamily: v("--font", "sans-serif"),
    },
    htmlLabels: false,
    flowchart: { htmlLabels: false },
  });
  return m;
}

/** One diagram as sanitized SVG, or the error as text. */
export async function renderMermaid(src) {
  try {
    const { svg } = await (await mermaid()).render(`coxswain-mermaid-${++mermaidSeq}`, src);
    return `<div class="diagram">${clean(svg, { styles: true })}</div>`;
  } catch (e) {
    return `<pre class="diagram-error">${escape(String(e?.message ?? e))}</pre>`;
  }
}

/** Markdown with $math$ (KaTeX) and ```mermaid blocks drawn as diagrams. */
export function renderMarkdown(src) {
  newDocument();
  return markdown(src);
}
async function markdown(src) {
  if (/\$|\\\(|\\\[/.test(src)) await withMath();
  const html = clean(await marked.parse(src));
  // Most documents have no diagram: no second parse and sanitizing for them. Without the
  // diagrams module the blocks stay code.
  if (!__MODULE_DIAGRAMS__ || !html.includes('class="language-mermaid"')) return html;
  const doc = new DOMParser().parseFromString(html, "text/html");
  for (const code of doc.querySelectorAll("pre > code.language-mermaid")) {
    // renderMermaid's result is already sanitized; parse it in an inert document too.
    const svg = new DOMParser().parseFromString(await renderMermaid(code.textContent), "text/html");
    code.parentElement.replaceWith(...doc.adoptNode(svg.body).childNodes);
  }
  return clean(doc.body.innerHTML, { styles: true });
}

// ------------------------------------------------------------ documents

/** Word .docx as HTML (text, headings, lists, tables, embedded images). */
export async function renderDocx(arrayBuffer) {
  const { default: mammoth } = await (__MODULE_DOCUMENTS__ ? import("mammoth") : notBuilt());
  const r = await mammoth.convertToHtml({ arrayBuffer });
  return clean(r.value);
}

/** A Jupyter notebook: markdown cells, highlighted code, and text, image and HTML outputs. */
export async function renderNotebook(json) {
  const nb = JSON.parse(json);
  const lang = nb.metadata?.kernelspec?.language ?? nb.metadata?.language_info?.name ?? "python";
  const join = (v) => (Array.isArray(v) ? v.join("") : (v ?? ""));
  const parts = [];
  newDocument();
  for (const cell of nb.cells ?? []) {
    const src = join(cell.source);
    if (cell.cell_type === "markdown") {
      parts.push(`<div class="cell md">${await markdown(src)}</div>`);
      continue;
    }
    if (cell.cell_type !== "code") continue;
    const n = cell.execution_count ?? " ";
    parts.push(`<div class="cell code"><span class="prompt">In [${escape(String(n))}]</span><pre class="hljs"><code>${highlight(src, lang)}</code></pre></div>`);
    for (const out of cell.outputs ?? []) {
      const data = out.data ?? {};
      if (out.output_type === "stream") parts.push(`<pre class="out">${escape(join(out.text))}</pre>`);
      else if (out.output_type === "error") parts.push(`<pre class="out err">${escape(`${out.ename}: ${out.evalue}`)}</pre>`);
      else if (data["image/png"]) parts.push(`<img class="out" src="data:image/png;base64,${escape(join(data["image/png"]).trim())}">`);
      else if (data["image/svg+xml"]) parts.push(`<div class="out">${clean(join(data["image/svg+xml"]))}</div>`);
      else if (data["text/html"]) parts.push(`<div class="out">${clean(join(data["text/html"]))}</div>`);
      else if (data["text/plain"]) parts.push(`<pre class="out">${escape(join(data["text/plain"]))}</pre>`);
    }
  }
  // Every part is sanitized or escaped already; a markdown cell's diagram keeps its styles.
  return clean(parts.join(""), { styles: true });
}

// ------------------------------------------------------------ Graphviz, slides, AsciiDoc

let vizReady;
/** A Graphviz graph (.dot, .gv) as sanitized SVG, drawn by Graphviz compiled to WebAssembly. */
export async function renderGraphviz(src) {
  vizReady ??= __MODULE_DIAGRAMS__ ? import("@viz-js/viz").then((m) => m.instance()) : notBuilt();
  try {
    return `<div class="diagram">${clean((await vizReady).renderString(src, { format: "svg" }))}</div>`;
  } catch (e) {
    return `<pre class="diagram-error">${escape(String(e?.message ?? e))}</pre>`;
  }
}

/** A PowerPoint deck's slides as HTML, drawn in the browser at once (layout, text, pictures,
 *  tables; not every font, effect or chart). LibreOffice, where there is one, follows with an
 *  exact rendering. */
export async function renderPptx(buffer) {
  const [{ pptxToHtml }, { default: JSZip }] = await (__MODULE_OFFICE__ ? Promise.all([import("@jvmr/pptx-to-html"), import("jszip")]) : notBuilt());
  const slides = await pptxToHtml(await mendPptx(JSZip, buffer), { width: 960, height: 540, scaleToFit: true, letterbox: false });
  return slides.map(clean);
}

/** Files saved by PowerPoint for the web start their XML parts with a byte order mark, which the
 *  browser's XML parser refuses, and name parts by absolute paths (`/ppt/slides/slide1.xml`)
 *  where the library expects relative ones. Both are mended before the library sees them. */
async function mendPptx(JSZip, buffer) {
  const zip = await JSZip.loadAsync(buffer);
  let changed = false;
  for (const name of Object.keys(zip.files).filter((n) => /\.(xml|rels)$/.test(n))) {
    const before = await zip.file(name).async("string");
    let xml = before.replace(/^\uFEFF/, "");
    if (name.endsWith(".rels") && xml.includes('Target="/')) {
      // "ppt/slides/_rels/slide1.xml.rels" describes "ppt/slides/slide1.xml": targets are relative to "ppt/slides/".
      const base = name.replace(/_rels\/[^/]*$/, "").split("/").filter(Boolean);
      xml = xml.replace(/Target="\/([^"]*)"/g, (_, abs) => {
        const to = abs.split("/");
        let i = 0;
        while (i < base.length && i < to.length - 1 && base[i] === to[i]) i++;
        return `Target="${[...Array(base.length - i).fill(".."), ...to.slice(i)].join("/")}"`;
      });
    }
    if (xml !== before) {
      zip.file(name, xml);
      changed = true;
    }
  }
  return changed ? zip.generateAsync({ type: "arraybuffer" }) : buffer;
}

/** AsciiDoc as HTML, in Asciidoctor's secure mode (no file includes), sanitized. Its diagram
 *  blocks (`[plantuml]`, `[d2]`, `[mermaid]` … over `----`, found by the core) are drawn:
 *  Mermaid and Graphviz here, the rest by their programs, installed or in an image already
 *  pulled, as pictures (`diagram(n)`: the SVG of block n, asked of the preview's session);
 *  one that cannot be drawn shows its source and why. `source` and `blocks` are the document
 *  with a placeholder for each diagram and the diagrams (`export::with_placeholders`). */
export async function renderAsciidoc({ source, blocks }, diagram) {
  const { convert } = await (__MODULE_DOCUMENTS__ ? import("@asciidoctor/core") : notBuilt());
  const html = clean(await convert(source, { safe: "secure", attributes: { showtitle: true } }));
  if (!blocks.length) return html;
  const doc = new DOMParser().parseFromString(html, "text/html");
  for (const el of doc.querySelectorAll("div.cx-diagram[data-n]")) {
    const b = blocks[Number(el.dataset.n)];
    if (!b) continue;
    let drawn;
    if (b.kind === "mermaid") drawn = await renderMermaid(b.text);
    else if (b.kind === "graphviz" || b.kind === "dot") drawn = await renderGraphviz(b.text);
    else
      drawn = await diagram(Number(el.dataset.n)).then(
        // A picture, never inline SVG: its styles and scripts stay inside it.
        async (svg) => {
          const src = `data:image/svg+xml;base64,${base64(svg)}`;
          // Loaded before it is shown: WebKit paints an SVG still loading its @font-face fonts (D2's)
          // without its text and does not paint it again (#882, #1011).
          await new Promise((done) => Object.assign(new Image(), { src, onload: done, onerror: done }));
          return `<div class="diagram"><img src="${src}" alt="${escape(b.kind)}"></div>`;
        },
        (err) => `<pre class="diagram-source">${escape(b.text)}</pre><p class="diagram-error">${escape(String(err?.message ?? err))}</p>`,
      );
    const part = new DOMParser().parseFromString(drawn, "text/html");
    el.replaceWith(...doc.adoptNode(part.body).childNodes);
  }
  return clean(doc.body.innerHTML, { styles: true });
}

