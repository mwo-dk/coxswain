// The documents' viewer (docs/previews/documents.md): Markdown, Mermaid, Graphviz, AsciiDoc,
// HTML pages, Word documents, notebooks and slide decks, drawn in the sealed web view
// (gui/src-tauri/src/sealed.rs). It runs in a frame with no origin, no network and no app API:
// it reads the one file its session serves (`../file/0`), and asks the app's page for the rest
// by message (DocsFrame.svelte):
//
//   { ready }               → { theme, dark, texts }: the page's colours and words
//   { fetch: name, id }     → { id, file } | { id, error }: a file beside the document (a
//                             picture, a style sheet), served as `../file/<file>`
//   { session: m, id }      → { id, reply } | { id, error }: a message to the preview's session
//                             (an AsciiDoc document's diagrams, `preview::document`)
//   { link: address }       the user clicked a web address: the page asks before opening it
//   { shown } | { error }   drawn, or why not
//   { key }                 one of the app's keys was pressed here (`appKey`): the page
//                           presses it where the frame sits
//
// Every message carries `docs: true`. The kind of document is the address's fragment.

import { appKey } from "../../src/frame-keys.js";
import { clean, escape, renderMarkdown, renderMermaid, renderGraphviz, renderAsciidoc, renderDocx, renderNotebook, renderPptx, setTexts } from "../../src/docs-render.js";

const main = document.getElementById("doc");
const kind = location.hash.slice(1);
let texts = {};

let seq = 0;
const waiting = new Map();
const post = (m) => parent.postMessage({ docs: true, ...m }, "*");
/** A question to the page; its answer. */
const ask = (m) =>
  new Promise((done, failed) => {
    const id = ++seq;
    waiting.set(id, { done, failed });
    post({ ...m, id });
  });

window.addEventListener("message", (e) => {
  if (e.source !== parent || !e.data || typeof e.data !== "object") return;
  const d = e.data;
  if (Number.isInteger(d.id) && waiting.has(d.id)) {
    const w = waiting.get(d.id);
    waiting.delete(d.id);
    return d.error !== undefined ? w.failed(new Error(String(d.error))) : w.done(d);
  }
  if (d.theme && !started) start(d);
});

let started = false;
async function start({ theme, dark, texts: words }) {
  started = true;
  const root = document.documentElement;
  for (const [k, v] of Object.entries(theme ?? {})) if (/^--[a-z0-9-]+$/.test(k) && typeof v === "string") root.style.setProperty(k, v);
  root.style.colorScheme = dark ? "dark" : "light";
  texts = words ?? {};
  setTexts(texts);
  main.innerHTML = `<p class="wait">${escape(texts.reading ?? "")}</p>`;
  try {
    await draw();
    post({ shown: true });
  } catch (err) {
    const why = String(err?.message ?? err);
    main.className = "";
    main.innerHTML = `<p class="error">${escape(why)}</p>`;
    post({ error: why.slice(0, 300) });
  }
}

/** The document, as bytes. */
async function file() {
  const r = await fetch("../file/0");
  if (!r.ok) throw new Error(r.status === 413 ? (texts.too_large ?? "too large") : `${r.status} ${r.statusText}`);
  return r.arrayBuffer();
}
/** Its text, as the app's viewers read text: UTF-16 by its mark, UTF-8, the character set an
 *  HTML page names in its head, else Windows-1252. */
async function text() {
  const b = new Uint8Array(await file());
  if (b[0] === 0xff && b[1] === 0xfe) return new TextDecoder("utf-16le").decode(b);
  if (b[0] === 0xfe && b[1] === 0xff) return new TextDecoder("utf-16be").decode(b);
  if (kind === "html") {
    const head = new TextDecoder("windows-1252").decode(b.subarray(0, 2048));
    const named = /<meta[^>]+charset\s*=\s*["']?([\w-]+)/i.exec(head)?.[1];
    if (named && !/^utf-?8$/i.test(named)) {
      try {
        return new TextDecoder(named).decode(b);
      } catch {
        // A name the browser does not know: as any other page.
      }
    }
  }
  // A long text is served cut at a byte count, maybe inside a letter: the cut letter goes, not
  // the whole text to Windows-1252.
  for (let cut = 0; cut <= 3 && cut < b.length; cut++) {
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(cut ? b.subarray(0, b.length - cut) : b);
    } catch {
      // one byte less
    }
  }
  return new TextDecoder("windows-1252").decode(b);
}

/** A file served, asked again while the app is busy answering others (503). */
async function served(n) {
  for (let tries = 0; ; tries++) {
    const r = await fetch(`../file/${n}`).catch(() => null);
    if (r?.status !== 503 || tries >= 6) return r;
    const wait = Number(r.headers.get("retry-after")) || 0.3;
    await new Promise((done) => setTimeout(done, Math.min(wait, 3) * 1000));
  }
}

async function draw() {
  switch (kind) {
    case "markdown":
      main.className = "markdown";
      main.innerHTML = await renderMarkdown(await text());
      return pictures(main, "");
    case "mermaid":
      main.className = "markdown";
      return void (main.innerHTML = await renderMermaid(await text()));
    case "graphviz":
      main.className = "markdown";
      return void (main.innerHTML = await renderGraphviz(await text()));
    case "asciidoc": {
      main.className = "markdown";
      const { reply } = await ask({ session: { adoc: true } });
      const diagram = (n) => ask({ session: { diagram: n } }).then(({ reply: r }) => (r?.svg ? r.svg : Promise.reject(new Error(r?.error ?? ""))));
      main.innerHTML = await renderAsciidoc(reply, diagram);
      return pictures(main, "");
    }
    case "docx":
      main.className = "markdown docx";
      return void (main.innerHTML = await renderDocx(await file()));
    case "notebook":
      main.className = "markdown notebook";
      return void (main.innerHTML = await renderNotebook(await text()));
    case "pptx": {
      main.className = "slides";
      const slides = await renderPptx(await file());
      return void (main.innerHTML = slides.map((s) => `<div class="slide">${s}</div>`).join(""));
    }
    case "html":
      return page(await text());
    default:
      throw new Error(kind);
  }
}

/** A page as it is, without its scripts: its own `<html>` and `<body>` with their attributes,
 *  so its rules for them, for `body > …` and a theme set on `<html>` apply as written (#1560);
 *  its own style sheets and pictures, from its folder. */
async function page(src) {
  const doc = new DOMParser().parseFromString(src, "text/html");
  // Its style sheets in their order, each under its `media`; an alternate or disabled one is
  // left out, as a browser leaves it.
  const sheets = [...doc.querySelectorAll('style, link[rel~="stylesheet" i][href]')].filter((el) => !el.hasAttribute("disabled") && !/\balternate\b/i.test(el.getAttribute("rel") ?? ""));
  // A page is drawn as a page: not in the app's theme, nor with the viewer's own style sheet.
  const root = document.documentElement;
  root.removeAttribute("style");
  for (const el of document.head.querySelectorAll('link[rel="stylesheet"]')) el.remove();
  attributes(doc.documentElement, root);
  // Light unless the page says otherwise: by its `<meta name="color-scheme">` (taken over, and
  // then no rule, since any rule would win over it), or by its own style sheets or its
  // `<html style>`, which win over this rule of no weight.
  const scheme = doc.querySelector('meta[name="color-scheme" i][content]');
  if (scheme) {
    const meta = document.createElement("meta");
    meta.name = "color-scheme";
    meta.content = scheme.getAttribute("content");
    document.head.append(meta);
  } else addStyle(":where(:root) { color-scheme: light; }");
  const body = document.createElement("body");
  body.innerHTML = clean(doc.body?.innerHTML ?? "");
  attributes(doc.body, body);
  document.body.replaceWith(body);
  // The page is in place: a style sheet that cannot be read is left out, not the page.
  for (const el of sheets) {
    try {
      let css = null;
      if (el.localName === "style") css = await urls(el.textContent, "");
      else {
        const name = local(el.getAttribute("href"), "");
        const text = name ? await sheetText(name) : null;
        if (text != null) css = await urls(text, name.replace(/[^/]*$/, ""));
      }
      const media = el.getAttribute("media")?.trim();
      if (css != null) addStyle(media && media !== "all" ? `@media ${media} {\n${css}\n}` : css);
    } catch {
      // left out
    }
  }
  await pictures(body, "");
}

/** An old page's colours and margins on its `<body>`, which the sanitizer would drop while it
 *  keeps `bgcolor`: green text on black stayed black on black. */
const PRESENTATIONAL = ["text", "link", "vlink", "alink", "topmargin", "leftmargin", "rightmargin", "bottommargin", "marginwidth", "marginheight"];

/** `from`'s attributes on `to`, those the sanitizer keeps (no `on…`), an old page's colours and
 *  margins too. */
function attributes(from, to) {
  if (!from) return;
  const probe = document.createElement("div");
  for (const a of from.attributes) {
    try {
      probe.setAttribute(a.name, a.value);
    } catch {
      // A name no element can carry.
    }
  }
  const kept = new DOMParser().parseFromString(clean(probe.outerHTML, { attrs: PRESENTATIONAL }), "text/html").body.firstElementChild;
  for (const a of kept?.attributes ?? []) to.setAttribute(a.name, a.value);
}

function addStyle(css) {
  const s = document.createElement("style");
  s.textContent = css;
  document.head.append(s);
}

/** A reference to a file beside the document, as a path in its folder (`base`: the folder of
 *  the file that names it); none for an address, an anchor, a root path or one that leaves it. */
function local(ref, base) {
  if (!ref || /^([a-z][a-z0-9+.-]*:|\/|#)/i.test(ref.trim())) return null;
  const parts = [];
  for (const p of (base + ref.trim().split(/[?#]/)[0]).split("/")) {
    if (p === "" || p === ".") continue;
    if (p === "..") {
      if (!parts.length) return null;
      parts.pop();
    } else {
      // A stray `%` (`50%off.png`) is the file's own name.
      let name = p;
      try {
        name = decodeURIComponent(p);
      } catch {
        // kept as written
      }
      parts.push(name);
    }
  }
  return parts.join("/") || null;
}

const asked = new Map();
/** The served number of a file beside the document, asked of the page once; none if refused. */
function beside(name) {
  if (!asked.has(name)) asked.set(name, ask({ fetch: name }).then((r) => r.file, () => null));
  return asked.get(name);
}

/** Pictures, video and sound named by a path beside the document, served; others (web
 *  addresses) dropped, as the frame's policy would refuse them. */
async function pictures(root, base) {
  for (const s of root.querySelectorAll("picture source")) s.remove();
  for (const [sel, attr] of [["img[src], video[src], audio[src], video source[src], audio source[src]", "src"], ["video[poster]", "poster"]]) {
    for (const el of root.querySelectorAll(sel)) {
      const src = el.getAttribute(attr);
      if (/^(data|blob):/i.test(src)) continue;
      el.removeAttribute("srcset");
      // One picture that cannot be read is left out, not the document.
      try {
        const name = local(src, base);
        const n = name && (await beside(name));
        if (n == null) el.removeAttribute(attr);
        else if (el.localName === "img") {
          // A picture as a blob, typed by its ending: files are served untyped, and an SVG shows
          // only as `image/svg+xml` (an `img` runs none of its scripts); asked again when busy.
          const r = await served(n);
          if (!r?.ok) el.removeAttribute(attr);
          else {
            const type = /\.svgz?$/i.test(name) ? "image/svg+xml" : "";
            el.setAttribute(attr, URL.createObjectURL(new Blob([await r.arrayBuffer()], { type })));
          }
        } else el.setAttribute(attr, `../file/${n}`);
      } catch {
        el.removeAttribute(attr);
      }
    }
  }
}

/** The most `@import`s a document's style sheets put in place, all told: a sheet that imports
 *  itself many times over would otherwise be read millions of times. */
const MOST_IMPORTS = 64;
let imported = 0;
const sheetTexts = new Map();
/** A style sheet beside the document, by its path: its text, read once; none if refused. */
function sheetText(name) {
  if (!sheetTexts.has(name))
    sheetTexts.set(name, (async () => {
      const n = await beside(name);
      const r = n == null ? null : await served(n);
      return r?.ok ? r.text() : null;
    })());
  return sheetTexts.get(name);
}

/** A style sheet's `url(…)`s of files beside the document, served; its `@import`s read and put
 *  in their place (four deep, `MOST_IMPORTS` in all at most), as the files are served untyped. */
async function urls(css, base, depth = 0) {
  const imports = /@import\s+(?:url\(\s*(["']?)([^"')]+)\1\s*\)|(["'])([^"']+)\3)\s*([^;]*);/gi;
  const inlined = await Promise.all([...css.matchAll(imports)].map(async (m) => {
    const name = depth < 4 && local(m[2] ?? m[4], base);
    if (!name || ++imported > MOST_IMPORTS) return "";
    const text = await sheetText(name);
    if (text == null) return "";
    const inner = await urls(text, name.replace(/[^/]*$/, ""), depth + 1);
    const media = m[5].trim();
    return media && media !== "all" ? `@media ${media} {\n${inner}\n}` : inner;
  }));
  let k = 0;
  css = css.replace(imports, () => inlined[k++]);
  const found = [...css.matchAll(/url\(\s*(["']?)([^"')]+)\1\s*\)/gi)];
  const to = await Promise.all(found.map(async (m) => {
    // Already served (an import's own, put in above).
    if (m[2].startsWith("../file/")) return m[0];
    const name = local(m[2], base);
    const n = name && (await beside(name));
    return n == null ? (/^data:/i.test(m[2]) ? m[0] : "none") : `url(../file/${n})`;
  }));
  let i = 0;
  return css.replace(/url\(\s*(["']?)([^"')]+)\1\s*\)/gi, () => to[i++]);
}

// A link: an anchor in the document scrolls; a web address goes to the page, which asks first.
document.addEventListener("click", (e) => {
  const a = e.target?.closest?.("a, area");
  if (!a) return;
  const raw = a.getAttribute("href") ?? a.getAttributeNS("http://www.w3.org/1999/xlink", "href");
  if (raw == null) return;
  if (raw.startsWith("#")) {
    // In the document: scrolled to, never a reload of the viewer.
    e.preventDefault();
    return document.getElementById(raw.slice(1))?.scrollIntoView();
  }
  e.preventDefault();
  let href = raw;
  try {
    href = new URL(raw, location.href).href;
  } catch {
    return;
  }
  if (/^(https?|mailto):/i.test(raw)) post({ link: href });
});

// The app's keys go to the app (#1570); scrolling and Tab stay here.
window.addEventListener(
  "keydown",
  (e) => {
    const key = appKey(e);
    if (!key) return;
    e.preventDefault();
    e.stopPropagation();
    post({ key });
  },
  true,
);

post({ ready: true });
