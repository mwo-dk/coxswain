<script>
  import { untrack, onDestroy } from "svelte";
  import { ui, tab, item, keyOf, lineHistory, openHistory, openGitView, switchBranch, newBranch, remoteRun, gitTool, openGitConfig, makeSearchable, makeExport, openSpace, convertMedia, resortSoon, convertEbook, transcribe, isSpeech } from "./app.svelte.js";
  import { pageUrl, renderPptx, drawioPages, renderMarkdown, renderMermaid, highlight, highlightOff, renderDocx, readSheet, renderNotebook, loadFont, clean, parseData, calendar, contacts, renderGraphviz, renderAsciidoc, readParquet } from "./renderers.js";
  import { invoke, convertFileSrc, basename, size, date, age, ageColor, previewKind, kindByName, moduleOff, viewerReads, MAX_WHOLE, looksLikeBom, looksLikeProvenance, looksLikeDhtml, sameEntry, CONVERTER, LOCKED, NEEDS_COPY, diskSeen, isOldPicture, isMedia, isEditable, isGeoText, isScad, isKicad } from "./lib.js";
  import { BomView, ProvenanceView, ChessView, NetronView, GoView } from "./views.js";
  import SealedFrame from "./SealedFrame.svelte";
  import CopyLine from "./CopyLine.svelte";
  import DiskNext from "./DiskNext.svelte";
  import LogView from "./LogView.svelte";
  import Blocks from "./Blocks.svelte";
    import { t, tn, num } from "./i18n.svelte.js";

  /** Set by App when the command output should show here instead of the file. */
  let { output = null, onclearoutput, notesFocus = false, onnotesfocused } = $props();

  const pane = $derived(tab());
  // The entry under the cursor, kept as the same object while a new listing of the folder (a
  // download growing next to it, a file saved there) brings it back unchanged: every preview
  // below reloads when it changes, and a big archive's list blanked and came back on each one.
  let kept = null;
  const raw = $derived.by(() => {
    const now = item(pane);
    if (!sameEntry(now, kept)) kept = now;
    return kept;
  });
  // A file inside an archive is not on disk: it is previewed through a copy out of it, made
  // when the cursor rests on it. A locked one waits for its password.
  // So is one in a history: the copy is the file as it was at that commit.
  const inside = $derived((!!pane?.archive || !!pane?.history) && !!raw && !raw.is_dir && raw.name !== "..");
  const inHistory = $derived(!!pane?.history && inside);
  /** Text and pictures inside an archive are read as they are unpacked, no copy made
   *  (`archive::head`, through `read_text` and `asset:`); logs, JSON Lines and a text over what
   *  `read_text` reads go to the log view, which pages through the entry as it is unpacked
   *  (`archive::stream`); a file that cannot be read so (locked,
   *  too large a picture, a game to put on its board) is listed here and gets its copy. PDFs,
   *  songs, videos and fonts, which the web view draws itself, come the same way up to 64 MB
   *  (`asset.rs`, `MAX_INSIDE`), a player's ranges from one unpacking. */
  let copied = $state([]);
  /** A PGN family file inside an archive: its games are read as it is unpacked
   *  (`chess::games::streams`, no copy); positions and a Go file up to 64 MB are unpacked into
   *  memory whole (`games::in_memory`), as a book is (a `.bin`, told by `chess_is_book` below);
   *  ChessBase and SCID come from a copy. */
  const chessInside = $derived(
    inside && !inHistory && !moduleOff("chess") && (/\.(pgn|pgn\.gz|pgn\.zst|pdn|pbn|kif|kifu|csa|epd|fen)$/i.test(raw.name) || (/\.sgf$/i.test(raw.name) && raw.size <= MAX_WHOLE)) && !copied.includes(raw.path),
  );
  /** Slide decks this page draws itself (`renderPptx`); other Office files go to LibreOffice. */
  const DECKS = ["pptx", "pptm", "ppsx", "potx"];
  const deck = (f) => previewKind(f) === "office" && DECKS.includes(ext(f));
  /** What the kind's viewer needs (`viewers::reads`): a stream or the whole file, read from
   *  memory as the archive unpacks it, or else a copy. A deck is read whole. */
  const reads = (f) => (deck(f) ? "whole" : viewerReads(previewKind(f)));
  /** The most of a file read whole: what its reader takes (`bytes`, 25 MB), else `MAX_WHOLE`. */
  const most = (f) => (["docx", "sheet", "notebook"].includes(previewKind(f)) || deck(f) ? 25 * 1024 * 1024 : MAX_WHOLE);
  // A `.bin` (maybe an opening book, told by `chess_is_book` below) is read from memory up to 64 MB.
  const direct = $derived(inside && !inHistory && (reads(raw) === "stream" || (reads(raw) === "whole" && raw.size <= most(raw))) && !(/\.bin$/i.test(raw.name) && raw.size > MAX_WHOLE) && !copied.includes(raw.path));
  /** A locked file read from memory whose password is wanted: asked for here, then read again
   *  (`tries`, which also makes the web view ask anew). The password is proved before anything
   *  shows: the core reads the file to its checksum first (`archive::head`). */
  let lockedAt = $state("");
  let tries = $state(0);
  /** The file a password was last given for: asked again, the pane says it did not open it. */
  let asked = $state("");
  /** How a file inside an archive is asked for from memory; a new `try` after each password. */
  const insideQuery = () => `?inside${tries ? `&try=${tries}` : ""}`;
  /** `path` as the web view asks for it: from memory when it is read so. */
  const src = (path) => convertFileSrc(path) + (direct ? insideQuery() : "");
  // Off the files read from memory: the last one unpacked (up to 64 MB) is let go.
  $effect(() => {
    if (!direct) invoke("inside_forget");
  });
  // A PDF's frame says nothing when its file cannot be served so (locked, say): asked first,
  // and from a copy then. The answer stays unpacked in memory for the frame's own request.
  $effect(() => {
    const cur = raw;
    if (!direct || previewKind(cur) !== "pdf") return;
    fetch(convertFileSrc(cur.path) + insideQuery(), { method: "HEAD" }).then(
      (r) => r.ok || failed(cur.path, r.status),
      () => needsCopy(cur.path),
    );
  });
  /** `path` gets its copy after all. */
  const needsCopy = (path) => !copied.includes(path) && (copied = [...copied.slice(-50), path]);
  /** Reading `path` from memory failed: locked (the core answers 401, `LOCKED`), its password
   *  is asked for here; anything else gets its copy. `status`: the answer, when known. `media`:
   *  a song or video served but not played (a codec the web view lacks) gets its copy too, whose
   *  player then offers a frame or waveform. */
  async function failed(path, status, media = false) {
    status ??= await fetch(convertFileSrc(path) + insideQuery(), { method: "HEAD" }).then((r) => r.status, () => 0);
    if (raw?.path !== path) return;
    if (status === 401) lockedAt = path;
    else if (status !== 200 || media) needsCopy(path);
  }
  let peeked = $state({ from: "", to: "", error: "" });
  $effect(() => {
    const cur = raw;
    if (!inside || direct || chessInside || untrack(() => peeked.from === cur.path && !peeked.error)) return;
    peeked = { from: cur.path, to: "", error: "" };
    const timer = setTimeout(() => peek(cur.path), 150);
    return () => clearTimeout(timer);
  });
  function peek(path) {
    invoke("archive_peek", { path }).then(
      (to) => peeked.from === path && (peeked = { from: path, to, error: "" }),
      (err) => peeked.from === path && (peeked = { from: path, to: "", error: String(err) }),
    );
  }
  /** Asks for the password of the archive at `path`, then does `then` again. */
  function unlock(
    path = peeked.from,
    // A large PGN in a locked 7z is read as it unpacks once the password is known, not from a copy.
    then = () => invoke("chess_streams", { path }).catch(() => false).then((ok) => (ok ? ((copied = copied.filter((c) => c !== path)), (peeked = { from: "", to: "", error: "" })) : peek(path))),
  ) {
    ui.modal = {
      kind: "input",
      feature: "archive_passwords",
      secret: true,
      title: t("archive.locked_title"),
      label: t("archive.locked_label"),
      value: "",
      ok: t("verb.unlock"),
      run: (password) => invoke("archive_password", { path, password }).then(then),
    };
  }
  const e = $derived(inside && peeked.from === raw.path && peeked.to ? { ...raw, path: peeked.to } : raw);
  /** Files only in the cloud the user asked to download here. Until then nothing reads one:
   *  every preview, fact and diff would download it. */
  let fetched = $state([]);
  const online = $derived(!!raw?.online && !raw.is_dir && !fetched.includes(raw.path));
  /** A JSON (Lines) or XML file whose first bytes turned out to be a BOM's or provenance's: { path, kind }. */
  let sniffed = $state({ path: "", kind: "" });
  /** GeoJSON, KML, GPX and OpenSCAD models with Source chosen: their text instead of their map
   *  or model. */
  const geoSource = $derived(!!e && !e.is_dir && ui.previewSource === true && (isGeoText(e.name) || isScad(e.name)));
  // What a file's bytes say where its name is not enough (`viewers::detect`): a .h5 holding a
  // Keras model is drawn by Netron, a .dot that is a Word template goes to the Office preview.
  // Inside an archive only once there is a copy: nothing is unpacked for this.
  $effect(() => {
    const cur = e;
    if (!cur || cur.is_dir || cur.online || !/\.(h5|dot)$/i.test(cur.name) || sniffed.path === cur.path || (inside && cur === raw)) return;
    invoke("viewer_detect", { path: cur.path }).then((k) => e?.path === cur.path && k !== previewKind(cur) && (sniffed = { path: cur.path, kind: k }), () => {});
  });
  // A file a plugin shows (#1199): one Coxswain shows as text, or of a type the user gave a
  // plugin in Settings → Plugins. Asked of every file on the disk the cursor comes to; the core
  // reads its first bytes only when an installed plugin may take it.
  $effect(() => {
    const cur = e;
    if (!ui.cfg.plugins || !cur || cur.is_dir || cur.online || inside || sniffed.path === cur.path) return;
    invoke("plugin_claims", { path: cur.path }).then((by) => by && e?.path === cur.path && (sniffed = { path: cur.path, kind: "plugin" }), () => {});
  });
  /** The kind whatever modules are off, and the kind shown: `text` when its module is off. */
  const kindAny = $derived(
    output ? "output" : online ? "online" : direct && lockedAt === raw.path ? "locked" : inside && e === raw && !direct && !chessInside ? "in-archive" : e && sniffed.path === e.path ? sniffed.kind : geoSource ? "text" : storeModel(e) ? "model" : kindByName(e),
  );
  // Read so that a change of `[modules] off` shows at once (`setModulesOff` follows it).
  const kind = $derived((ui.cfg?.settings?.modules_off, moduleOff(kindAny) ? "text" : kindAny));
  /** The one door (#1325): core opens the preview session of the file shown and names its arm
   *  (`preview_open`). `legacy` is what this file draws below, by `kind`; each part of #1325
   *  adds the renderer of its arm. Until core answers, `legacy`. */
  let opened = $state({ path: "", kind: "", arm: "legacy" });
  let bodyW = $state(0);
  let bodyH = $state(0);
  /** The file the door is asked about: by its path, so a refresh that hands over a new entry
   *  for the same file keeps its session. */
  const doorPath = $derived(e && !e.is_dir ? e.path : "");
  $effect(() => {
    const path = doorPath;
    const k = kindAny;
    // The session of the file shown before closed with its blocks: never draw it again.
    if (untrack(() => opened.path) !== path || untrack(() => opened.kind) !== k) opened = { path: "", kind: "", arm: "legacy" };
    if (!path || ["output", "online", "locked", "in-archive"].includes(k)) return;
    const size = untrack(() => ({ width: Math.round(bodyW), height: Math.round(bodyH) }));
    // A plugin's session starts only where the cursor stops (150 ms): one running over files
    // starts none, and a plugin has at most four at once.
    let gone = false;
    const go = () => !gone && invoke("preview_open", { path, kind: k, ...size }).then(
      // A session opened for a file or kind no longer shown, or after the pane closed, is closed
      // at once; the blocks close theirs.
      (o) => (!paneGone && e?.path === path && kindAny === k ? (opened = { path, kind: k, ...o }) : o.id && invoke("preview_close", { id: o.id })),
      // A plugin that could not open says why where its preview would be.
      (err) => k === "plugin" && !paneGone && e?.path === path && (opened = { path, kind: k, arm: "legacy", error: String(err?.message ?? err) }),
    );
    if (k !== "plugin") return void go();
    const wait = setTimeout(go, 150);
    return () => {
      gone = true;
      clearTimeout(wait);
    };
  });
  let paneGone = false;
  onDestroy(() => (paneGone = true));
  const arm = $derived(opened.path === e?.path && opened.kind === kindAny ? opened.arm : "legacy");
  // The first time a file of a module that is off is shown as text: which module would show it
  // (asked once a module while the page is open; the core remembers it for good).
  const noticed = new Set();
  $effect(() => {
    const m = (ui.cfg?.settings?.modules_off, moduleOff(kindAny));
    if (!m || noticed.has(m)) return;
    noticed.add(m);
    invoke("module_notice", { module: m, key: ui.cfg.actions.settings?.[1] ?? "" }).then((text) => text && (ui.status = text), () => {});
  });
  /** A blob of a model store that holds weights (Ollama's, a Hugging Face one's): by the name the
   *  store gives it (`local_models::names`), as its own name says nothing. */
  function storeModel(f) {
    const m = f && !f.is_dir && pane.models?.[f.name];
    return !!m && (!m.includes(" · ") || /\.(gguf|safetensors)$|pytorch_model.*\.bin$/i.test(m));
  }
  let text = $state("");
  let html = $state("");
  let truncated = $state(false);
  let binary = $state(false);
  let note = $state("");
  let noteDir = "";
  let noteArea = $state();
  let summary = $state(null);

  const LIMIT = 512 * 1024;
  /** A hex dump shows this much (read_text). */
  const HEX_LIMIT = 64 * 1024;

  /** A draw.io diagram, drawn by draw.io's viewer in a sealed web view (SealedFrame): the XML
   *  goes to it by message once it is ready; its pages are the tabs above it, which pick the page
   *  the same way. */
  let drawioPage = $state(0);
  let drawioShown = $state(false);
  let drawioError = $state("");
  let drawioReply = null;
  function drawioMessage(m, reply, xml) {
    if (!m.drawio) return;
    if (m.ready) {
      drawioReply = reply;
      drawioPage = 0;
      drawioShown = false;
      drawioError = "";
      reply({ xml });
    } else if (m.shown) drawioShown = true;
    else if (typeof m.error === "string") drawioError = m.error.slice(0, 300);
  }
  function showPage(i) {
    drawioPage = i;
    drawioReply?.({ page: i });
  }
  /** Markdown, Mermaid and data files: show the rendered result or tree, or the source. Kept across files. */
  const source = $derived(ui.previewSource === true);
  /** Provenance's decoded statements, as a tree. */
  const statement = $derived(ui.previewSource === "statement");
  /** For a file git has changes for: show the file, or its diff. Kept across files. */
  const showDiff = $derived(ui.previewDiff);
  const ext = (f) => f.name.split(".").pop().toLowerCase();
  const gitKind = $derived(e && !e.is_dir ? (pane.git?.files[e.name] ?? pane.git?.all)?.kind : undefined);
  // In a history the diff is what that commit changed in the file.
  // In a ZFS snapshot it is how the file now differs from the snapshot's.
  const inSnapshot = $derived(!!pane.snapshot?.snapshot && !!e && !e.is_dir);
  const hasDiff = $derived((gitKind && !["untracked", "ignored"].includes(gitKind)) || (inHistory && !!pane.history.commit) || inSnapshot);
  /** The last commit of the entry, `null` when older than the walk, undefined when untracked. */
  const last = $derived(e && e.name !== ".." ? pane.last?.[e.name] : undefined);
  const diffing = $derived(hasDiff && showDiff && !online);
  /** Who changed each line (`blame`): for a text file of a repository on disk. */
  const canBlame = $derived(!!e && !e.is_dir && e.name !== ".." && !!pane?.git && !inside && !inSnapshot && !online && TEXTUAL.includes(kind));
  const blaming = $derived(canBlame && ui.previewBlame && !diffing);
  /** The file's lines, each with its commit: `{ path, rows, cut }`, or `{ path, error }`. */
  let blamed = $state(null);
  $effect(() => {
    const cur = e;
    if (!blaming) return void (blamed = null);
    blamed = { path: cur.path };
    const timer = setTimeout(async () => {
      try {
        const [b, [s, trunc]] = await Promise.all([invoke("git_blame", { path: cur.path }), invoke("read_text", { path: cur.path, max: LIMIT })]);
        if (e?.path !== cur.path) return;
        const lines = s.split("\n");
        if (lines.at(-1) === "") lines.pop();
        blamed = { path: cur.path, cut: b.cut || trunc, rows: lines.map((text, i) => ({ text, who: b.commits[b.lines[i]] })) };
      } catch (err) {
        if (e?.path === cur.path) blamed = { path: cur.path, error: String(err) };
      }
    }, 150);
    return () => clearTimeout(timer);
  });
  /** Parsed forms of textual files: a data tree, calendar events or contact cards. */
  let tree = $state(undefined);
  /** A log, JSON Lines, or a text too big to read whole: shown by the log view, a screen at a
   *  time (LogView.svelte). */
  let logPath = $state("");
  let cards = $state(null);
  /** Kinds whose text is read here; the rest are drawn by a renderer or by the Rust side. */
  const TEXTUAL = ["text", "markdown", "mermaid", "data", "jsonl", "calendar", "contacts", "log", "graphviz", "asciidoc", "html", "bom", "provenance"];
  /** An HTML file as a page for the sandboxed frame. */
  let page = $state("");

  // Load text-like previews; debounced so holding an arrow key stays smooth.
  $effect(() => {
    const cur = e;
    const k = kind;
    text = "";
    html = "";
    page = "";
    tree = undefined;
    logPath = "";
    cards = null;
    const src = source;
    const diff = diffing;
    const stmt = statement;
    if (!cur || cur.is_dir || !(TEXTUAL.includes(k) || diff)) return;
    // The BOM and provenance views read the file themselves; only the source (and provenance's
    // decoded statements) are read here.
    if (k === "bom" && !src && !diff) return;
    if (k === "provenance" && !src && !diff && !stmt) return;
    const timer = setTimeout(async () => {
      try {
        if (diff) {
          // In a history the diff is git's, of the file there, not of the copy shown.
          const d = await invoke("git_diff", { path: inHistory ? raw.path : cur.path });
          const h = d ? await highlightOff(d, "diff") : highlight(t("preview.no_changes"), "plaintext");
          if (e?.path === cur.path) h == null ? (text = d) : (html = h);
          return;
        }
        // A Polyglot opening book: its moves on a board (ChessView), unless the source is asked for.
        if (k === "text" && !src && !moduleOff("chess") && /\.bin$/i.test(cur.name) && (await invoke("chess_is_book", { path: cur.path }))) {
          if (e?.path !== cur.path) return;
          ui.book = cur.path;
          sniffed = { path: cur.path, kind: "chess" };
          return;
        }
        // A log is read a screen at a time, whatever its size.
        if (k === "log") return void (logPath = cur.path);
        const unpacked = direct;
        const [s, trunc, bin] = await invoke("read_text", { path: cur.path, max: LIMIT }).catch((err) => {
          // Locked: its password asked for, and read from memory again; anything else that
          // cannot be read as it is unpacked: from a copy, as before.
          if (unpacked && String(err).includes(LOCKED)) lockedAt = cur.path;
          else if (unpacked) needsCopy(cur.path);
          throw err;
        });
        if (e?.path !== cur.path) return;
        // A `.dot` that is no text is a Word template (`viewers::detect`): to Office, also when
        // `viewer_detect` above did not say so (a cloud file downloaded only now).
        if (bin && k === "graphviz") {
          [truncated, binary] = [trunc, bin];
          return void (sniffed = { path: cur.path, kind: "office" });
        }
        // A DhtmlXQ xiangqi game (`chess::sniff`): on its board, unless the source is asked for.
        if (!bin && k === "text" && !src && !moduleOff("chess") && looksLikeDhtml(cur.name, s)) {
          ui.book = cur.path;
          sniffed = { path: cur.path, kind: "chess" };
          return;
        }
        truncated = trunc;
        binary = bin;
        if (!bin && !moduleOff("provenance") && (k === "data" || k === "text" || k === "jsonl") && /\.(json|jsonl|ndjson)$/i.test(cur.name) && looksLikeProvenance(s)) {
          sniffed = { path: cur.path, kind: "provenance" };
          if (!src) return;
        } else if (!bin && !moduleOff("bom") && (k === "data" || k === "text") && /\.(json|xml)$/i.test(cur.name) && looksLikeBom(s)) {
          // A statement with a CycloneDX predicate is provenance first.
          sniffed = { path: cur.path, kind: "bom" };
          if (!src) return;
        }
        if (k === "provenance" && stmt && !src) {
          tree = await invoke("provenance_statements", { path: cur.path });
          return;
        }
        if (!bin && !src && k === "data") {
          try {
            tree = await parseData(s, ext(cur));
            return;
          } catch {
            // Not parseable (or cut off at the size limit): show the source instead.
          }
        }
        // JSON Lines, and a text larger than what is read here: in the log view, every line
        // (inside an archive as it is unpacked).
        if (!bin && (k === "jsonl" || (k === "text" && trunc))) return void (logPath = cur.path);
        if (!bin && k === "calendar" && !src) return void (cards = { events: calendar(s) });
        if (!bin && k === "contacts" && !src) return void (cards = { people: contacts(s) });
        if (!bin && k === "html" && !src) return void (page = pageUrl(convertFileSrc(cur.path), cur.path));
        // Rendered markdown and diagrams come back sanitized from renderers.js.
        const render = { markdown: renderMarkdown, mermaid: renderMermaid, graphviz: renderGraphviz, asciidoc: renderAsciidoc }[k];
        const rendered = bin || src || !render ? "" : await render(s);
        if (e?.path !== cur.path) return;
        if (rendered) {
          html = rendered;
        } else if (!bin && s.length < 200_000) {
          const lang = { markdown: "markdown", mermaid: "plaintext", jsonl: "json", calendar: "plaintext", contacts: "plaintext", graphviz: "plaintext", asciidoc: "asciidoc" }[k];
          // The grammar the core picks by name and text (code::language), else the extension.
          const h = await highlightOff(s, lang ?? (await invoke("code_language", { path: cur.path, head: s.slice(0, 4096) })) ?? ext(cur));
          if (e?.path !== cur.path) return;
          h == null ? (text = s) : (html = h);
        } else {
          text = s;
        }
      } catch (err) {
        text = String(err);
      }
    }, 80);
    return () => clearTimeout(timer);
  });

  // Documents, notebooks, spreadsheets and fonts, each rendered by a library loaded on first use.
  let rich = $state(null);
  let sheetName = $state("");
  $effect(() => {
    const cur = e;
    const k = kind;
    const was = untrack(() => rich);
    if (was?.face) document.fonts.delete(was.face);
    rich = null;
    const deck = k === "office" && DECKS.includes(ext(cur));
    // Inside an archive: from memory (`?inside`), else from a copy after all.
    const unpacked = direct;
    const read = (render) => render(cur.path, unpacked && insideQuery()).catch((err) => {
      if (unpacked) failed(cur.path);
      throw err;
    });
    if (!["docx", "notebook", "sheet", "font", "parquet", "drawio"].includes(k) && !deck) return;
    const timer = setTimeout(async () => {
      let r;
      try {
        if (k === "docx") r = { html: await read(renderDocx) };
        else if (k === "notebook") r = { html: await read(renderNotebook) };
        else if (k === "font") r = await read(loadFont);
        else if (k === "parquet") r = { parquet: await read(readParquet) };
        else if (deck) r = { slides: await read(renderPptx) };
        else if (k === "drawio") {
          // The file, or the diagram inside a .drawio.svg or .drawio.png (export::drawio_xml).
          const xml = await invoke("drawio_xml", { path: cur.path });
          r = xml ? { drawio: xml, pages: drawioPages(xml) } : { error: t("preview.drawio_none") };
          // A new diagram starts unshown, on its first page, until its frame says otherwise.
          (drawioShown = false), (drawioError = ""), (drawioPage = 0);
        }

        else r = { sheet: await read(readSheet) };
      } catch (err) {
        r = { error: String(err?.message ?? err) };
      }
      if (e?.path !== cur.path) {
        if (r.face) document.fonts.delete(r.face);
        return;
      }
      if (r.sheet) sheetName = r.sheet.names[0] ?? "";
      rich = r;
    }, 80);
    return () => clearTimeout(timer);
  });
  const rows = $derived(rich?.sheet && sheetName ? rich.sheet.rows(sheetName) : []);

  // Formats read by the Rust side: SQLite, EPUB, certificates, e-mail, property lists.
  let backend = $state(null);
  $effect(() => {
    const cur = e;
    const k = kind;
    backend = null;
    if (!["sqlite", "epub", "cert", "mail", "plist"].includes(k) || diffing) return;
    const cmd = { sqlite: "sqlite_info", epub: "epub_preview", cert: "cert_info", mail: "mail_preview", plist: "plist_xml" }[k];
    const timer = setTimeout(async () => {
      const r = await invoke(cmd, { path: cur.path }).then(
        (v) => ({ [k]: v }),
        (err) => ({ error: String(err) }),
      );
      if (e?.path === cur.path) backend = r;
    }, 80);
    return () => clearTimeout(timer);
  });

  // An old picture (TIFF, TGA, Amiga IFF, PCX, Photoshop, JPEG XL, …): a PNG the core makes and
  // the cache keeps, page by page (a TIFF has pages). One that is none after all (a .hdr of
  // another program) is shown as text.
  let pic = $state(null);
  let picAt = $state({ path: "", page: 0 });
  const picPage = $derived(picAt.path === e?.path ? picAt.page : 0);
  $effect(() => {
    const cur = e;
    const page = picPage;
    if (untrack(() => pic?.path !== cur?.path)) pic = null;
    if (kind !== "picture") return;
    const timer = setTimeout(async () => {
      const unpacked = direct;
      const r = await invoke("old_picture", { path: cur.path, page, side: 2048 }).catch((err) => ({ error: String(err) }));
      if (e?.path !== cur.path) return;
      // Read from memory: locked, its password asked for; too large (over 64 MB) or a GeoTIFF,
      // from a copy. A spoiled picture or one of too many pixels says so: a copy would too.
      if (unpacked && r?.error?.includes(LOCKED)) return void (lockedAt = cur.path);
      if (unpacked && r?.error?.startsWith(NEEDS_COPY)) return void needsCopy(cur.path);
      if (r === null) return void (sniffed = { path: cur.path, kind: "text" });
      pic = { ...r, path: cur.path };
    }, 80);
    return () => clearTimeout(timer);
  });

  // A comic (.cbz): its pages one by one, each read out of it into memory when shown (a copy
  // only for one that cannot be read so: locked, over 64 MB).
  let comic = $state(null);
  let comicAt = $state({ path: "", page: 0 });
  const comicPage = $derived(comicAt.path === e?.path ? comicAt.page : 0);
  let comicShown = $state(null);
  $effect(() => {
    const cur = e;
    comic = null;
    comicShown = null;
    if (kind !== "comic") return;
    const timer = setTimeout(async () => {
      const r = await invoke("comic_pages", { path: cur.path }).then(
        (pages) => ({ path: cur.path, pages }),
        (err) => ({ path: cur.path, pages: [], error: String(err) }),
      );
      if (e?.path === cur.path) comic = r;
    }, 80);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    const c = comic;
    const n = comicPage;
    if (!c?.pages.length) return;
    const inner = c.pages[Math.min(n, c.pages.length - 1)];
    const timer = setTimeout(async () => {
      try {
        const path = `${c.path}/${inner}`;
        const old = isOldPicture(inner) ? await invoke("old_picture", { path, page: 0, side: 2048 }).catch(() => null) : null;
        const url = old ? convertFileSrc(old.file) : convertFileSrc(path) + "?inside&once";
        if (comic === c) comicShown = { inner, path, url };
      } catch (err) {
        if (comic === c) comicShown = { inner, error: String(err) };
      }
    }, 60);
    return () => clearTimeout(timer);
  });

  /** A comic's page that cannot be read into memory: from a copy, as before (once). */
  async function comicCopy(shown) {
    if (shown.copied) return;
    try {
      let file = await invoke("archive_peek", { path: shown.path });
      if (isOldPicture(shown.inner)) file = (await invoke("old_picture", { path: file, page: 0, side: 2048 }))?.file ?? file;
      if (comicShown === shown) comicShown = { ...shown, url: convertFileSrc(file), copied: true };
    } catch (err) {
      if (comicShown === shown) comicShown = { inner: shown.inner, error: String(err) };
    }
  }

  // Tracker music: its instruments' and samples' names (its facts come with the others). A
  // .mod that is Modula-2 source is shown as text.
  let tracker = $state(null);
  $effect(() => {
    const cur = e;
    tracker = null;
    if (kind !== "tracker") return;
    const timer = setTimeout(async () => {
      const r = await invoke("module_names", { path: cur.path }).catch(() => null);
      if (e?.path !== cur.path) return;
      if (r === null) return void (sniffed = { path: cur.path, kind: "text" });
      tracker = { names: r };
    }, 80);
    return () => clearTimeout(timer);
  });

  // Coxswain's own name index or search store (by what it holds, wherever it is): what it holds,
  // with Settings at Disk use and, for the one in use, its Clear.
  let own = $state(null);
  let ownSaid = $state("");
  let ownClearing = $state(false);
  $effect(() => {
    const cur = e;
    own = null;
    ownSaid = "";
    ownClearing = false;
    if (!cur || cur.is_dir || inside || diffing || !/\.(bin|db|sqlite3?|db3)$/i.test(cur.name)) return;
    const timer = setTimeout(async () => {
      const r = await invoke("own_store", { path: cur.path }).catch(() => null);
      if (e?.path === cur.path) own = r;
    }, 80);
    return () => clearTimeout(timer);
  });
  async function clearOwn() {
    if (!ownClearing) return (ownClearing = true);
    ownClearing = false;
    ownSaid = await invoke("disk_clear", { id: own.item, models: false, outside: false }).catch((err) => String(err));
  }

  // A song's waveform above its player, a video's frame as the player's poster: made by ffmpeg
  // when it runs without a pull (installed, or its image there), else none.
  let still = $state(null);
  $effect(() => {
    const cur = e;
    still = null;
    if ((kind !== "audio" && kind !== "video") || !cur || online || inside) return;
    const timer = setTimeout(async () => {
      const file = await invoke("media_thumbnail", { path: cur.path, tool: kind === "audio" ? "waveform" : "ffmpeg" }).catch(() => null);
      if (file && e?.path === cur.path) still = { path: cur.path, file };
    }, 200);
    return () => clearTimeout(timer);
  });

  // Facts under any file: photo EXIF, audio tags, what an executable is built for.
  let facts = $state([]);
  $effect(() => {
    const cur = e;
    facts = [];
    if (!cur || (cur.is_dir && kind !== "netron") || online) return;
    const timer = setTimeout(async () => {
      const f = await invoke("file_facts", { path: cur.path }).catch(() => []);
      if (e?.path === cur.path) facts = f;
    }, 120);
    return () => clearTimeout(timer);
  });

  // A GPX file's map: drawn by the core without GDAL (gpx_map), kept in the preview cache.
  let gpxMap = $state(null);
  $effect(() => {
    const cur = e;
    gpxMap = null;
    if (kind !== "gpx" || !cur) return;
    const timer = setTimeout(async () => {
      const file = await invoke("gpx_map", { path: cur.path }).catch((err) => ({ error: String(err) }));
      if (e?.path === cur.path) gpxMap = { path: cur.path, file };
    }, 120);
    return () => clearTimeout(timer);
  });
  /** A TIFF whose facts name a coordinate system is a GeoTIFF: *Convert geodata* takes it. */
  const geoTiff = $derived(!!e && /\.tiff?$/i.test(e.name) && facts.some(([k]) => k === t("geo.crs")));
  // A GeoTIFF of heights or measurements the picture reader cannot draw: GDAL's map of it instead.
  $effect(() => {
    if (kind === "picture" && pic?.error && geoTiff && e) sniffed = { path: e.path, kind: "geo" };
  });
  // A recording's transcript (Transcribe speech, `transcribe`): asked of the search helper, and
  // again every few seconds while it is waiting or under way.
  let heard = $state(null);
  $effect(() => {
    const cur = e;
    heard = null;
    if (!cur || cur.is_dir || online || !isSpeech(cur.name) || pane.archive) return;
    let timer;
    const ask = async () => {
      const tr = await invoke("transcript", { path: cur.path }).catch(() => null);
      if (e?.path !== cur.path) return;
      heard = tr;
      if (tr && !tr.finished && !tr.failed) timer = setTimeout(ask, 3000);
    };
    timer = setTimeout(ask, 150);
    return () => clearTimeout(timer);
  });
  const clock = (s) => (s >= 3600 ? `${Math.floor(s / 3600)}:${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`);

  const days = (secs) => Math.round(secs / 86400);

  // A PDF with no text on its pages (a scan): the pane offers to make it searchable. Looked at
  // once the PDF has been shown a second, up to 15 MB (searchable::scanned), and each answer kept
  // for that file as it is (path, size, date), so walking through a folder reads none.
  let scanned = $state("");
  const scans = new Map();
  $effect(() => {
    const cur = e;
    scanned = "";
    if (kind !== "pdf" || !cur || direct || cur.size > 15e6) return;
    const id = `${cur.path}\0${cur.size}\0${cur.modified}`;
    if (scans.has(id)) return void (scanned = scans.get(id) ? cur.path : "");
    const timer = setTimeout(async () => {
      const is = await invoke("pdf_scanned", { path: cur.path }).catch(() => false);
      scans.set(id, is);
      if (is && e?.path === cur.path) scanned = cur.path;
    }, 1000);
    return () => clearTimeout(timer);
  });

  // Previews made by an external tool (convert.rs): pick an engine, render, show the cached result.
  let conv = $state(null);
  const engineOf = (c) => c.engines.find((x) => x.id === ui.previewEngine[c.tool] && x.available) ?? c.engines.find((x) => x.available);
  /** When no program is installed and the container would need a download or is not there:
   *  the sentence that says what would show the file, the install line, and the container to
   *  pull with (an engine), its size. */
  function wouldOf(c) {
    const local = c.engines.filter((x) => x.id.startsWith("local:"));
    const ctr = c.engines.find((x) => x.id.startsWith("container:"));
    if (local.some((x) => x.available) || (ctr?.available && !ctr.needs_pull)) return null;
    const program = local[0]?.label;
    const size = ctr?.size ? ` (${ctr.size})` : "";
    // Kroki's diagram kinds have no program of their own to install: a container is the way.
    const text = !program ? t("convert.container_only", { tool: c.tool }) : ctr?.available ? t("ptools.would", { program, size }) : ctr?.image ? t("ptools.would_runtime", { program, size }) : t("ptools.would_install", { program });
    return { text, note: ctr && !ctr.available && ctr.image ? ctr.note : "", install: local.find((x) => x.install)?.install, pull: ctr?.available ? ctr : null };
  }
  $effect(() => {
    const cur = e;
    const spec = CONVERTER[kind];
    // A preview tool's choice changed (Preview with…, Settings): looked up again.
    ui.toolsChanged;
    conv = null;
    if (!spec || !cur || diffing) return;
    let later;
    const timer = setTimeout(async () => {
      const engines = await invoke("preview_engines", { tool: spec.tool }).catch(() => []);
      if (e?.path !== cur.path) return;
      conv = { ...spec, path: cur.path, engines, status: "idle", result: null, error: "" };
      const eng = engineOf(conv);
      if (!eng) return;
      const cached = await invoke("convert", { path: cur.path, tool: spec.tool, engine: eng.id, cachedOnly: true }).catch(() => null);
      if (conv?.path !== cur.path) return;
      if (cached) Object.assign(conv, { status: "done", result: cached });
      // Quick tools run by themselves, unless a container image still has to be pulled; slow
      // ones once the file has stayed selected a moment. What was made before shows at once.
      else if ((typeof spec.auto === "string" ? ui.cfg.settings[spec.auto] : spec.auto) && !eng.needs_pull) later = setTimeout(() => conv?.path === cur.path && renderConv(), Math.max(0, (spec.wait ?? 150) - 150));
    }, 150);
    return () => (clearTimeout(timer), clearTimeout(later));
  });

  // While a container run pulls its image, show the runtime's progress line, with Stop.
  let pulling = $state(null);
  $effect(() => {
    if (conv?.status !== "running") return void (pulling = null);
    const own = engineOf(conv)?.image;
    const id = setInterval(async () => {
      const p = await invoke("pull_progress").catch(() => ({}));
      // Only this preview's own image when it has one: Stop must not end another job's pull.
      const [image, line] = own ? (own in p ? [own, p[own]] : []) : (Object.entries(p)[0] ?? []);
      pulling = image ? { image, text: `${t("convert.pulling", { image: image.split("@")[0] })} ${line ?? ""}` } : null;
    }, 500);
    return () => clearInterval(id);
  });

  async function renderConv(engineId) {
    const c = conv;
    if (!c) return;
    if (engineId) ui.previewEngine = { ...ui.previewEngine, [c.tool]: engineId };
    const eng = engineOf(c);
    if (!eng) return;
    Object.assign(c, { status: "running", error: "", result: null });
    try {
      const r = await invoke("convert", { path: c.path, tool: c.tool, engine: eng.id, cachedOnly: false });
      if (conv === c) Object.assign(c, { status: "done", result: r });
    } catch (err) {
      if (conv === c) Object.assign(c, { status: "error", error: String(err) });
    }
  }

  /** DuckDB's JSON rows as a table. */
  const jsonTable = (text) => {
    const rows = JSON.parse(text || "[]");
    const cols = rows.length ? Object.keys(rows[0]) : [];
    return [cols, ...rows.map((r) => cols.map((c) => String(r[c] ?? "")))];
  };

  // Archive: what is inside.
  let archive = $state(null);
  async function listArchive(cur) {
    const r = await invoke("archive_list", { path: cur.path }).catch((err) => ({ error: String(err) }));
    if (e?.path === cur.path) archive = r;
  }
  $effect(() => {
    const cur = e;
    archive = null;
    if (kind !== "archive") return;
    const timer = setTimeout(() => listArchive(cur), 80);
    return () => clearTimeout(timer);
  });

  // Disk image (or CHM, CBR): its facts, what can be done next, and while it opens like a
  // folder what is inside. A .vhd or .img that is none (VHDL source) is shown as text.
  let disk = $state(null);
  $effect(() => {
    const cur = e;
    disk = null;
    if (kind !== "disk_image") return;
    const timer = setTimeout(async () => {
      const r = await invoke("disk_image_facts", { path: cur.path }).catch((err) => ({ error: String(err) }));
      if (e?.path !== cur.path) return;
      if (r === null) return void (sniffed = { path: cur.path, kind: "text" });
      if (!r.error) diskSeen.add(cur.path);
      disk = r;
      if (r.opens) listArchive(cur);
    }, 80);
    return () => clearTimeout(timer);
  });

  // Folder: summary and notes.
  $effect(() => {
    const cur = e;
    summary = null;
    if (kind !== "folder" || !cur || cur.name === "..") return;
    // A big folder answering after the cursor moved on must not show under another.
    let live = true;
    const timer = setTimeout(async () => {
      try {
        const r = await invoke("dir_summary", { dir: cur.path, showHidden: ui.showHidden });
        if (live) summary = r;
      } catch {
        if (live) summary = null;
      }
    }, 80);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });

  // Notes belong to the folder under the cursor, or to the current folder for files.
  const notesDir = $derived(e?.is_dir && e.name !== ".." ? e.path : pane?.dir);
  $effect(() => {
    const dir = notesDir;
    if (!dir) return;
    // Only the answer for the folder still under the cursor: a slow one must not land late.
    // A note that cannot be read is not saved over either.
    let live = true;
    invoke("get_note", { dir }).then(
      (n) => live && ((note = n), (noteDir = dir)),
      () => live && ((note = ""), (noteDir = "")),
    );
    return () => (live = false);
  });
  // Alt+N asks for the notes once: the field takes the focus and the request is spent, so it
  // is not taken again each time the preview pane opens or the field is drawn anew.
  $effect(() => {
    if (notesFocus && noteArea) {
      noteArea.focus();
      onnotesfocused?.();
    }
  });

  async function saveNote() {
    if (!noteDir) return;
    try {
      await invoke("set_note", { dir: noteDir, text: note });
    } catch (e) {
      return void (ui.status = String(e));
    }
    const tb = tab();
    if (tb.dir === noteDir) tb.hasNotes = !!note.trim();
  }

  /** A link in a rendered file: the webview never leaves the app; web links open in the browser. */
  function linkClick(ev) {
    const a = ev.target?.closest?.("a[href]");
    if (!a) return;
    ev.preventDefault();
    if (/^(https?|mailto):/i.test(a.href)) invoke("open_path", { path: a.href });
  }

  async function calcSize() {
    // The cursor may have moved on by the time a big folder is measured.
    const [path, p] = [e.path, pane];
    try {
      const r = (await invoke("dir_sizes", { paths: [path] }))[path];
      if (r) p.sizes[path] = r[0];
      resortSoon(p);
    } catch (err) {
      ui.status = String(err);
    }
  }
</script>

{#snippet node(key, v, depth)}
  {#if v !== null && typeof v === "object" && typeof v.toISOString !== "function"}
    {@const entries = Object.entries(v)}
    <details open={depth < 2}>
      <summary>{#if key !== null}<span class="k">{key}</span>{/if} <span class="meta">{Array.isArray(v) ? `[${v.length}]` : `{${entries.length}}`}</span></summary>
      <div class="kids">
        {#each entries.slice(0, 500) as [k, c] (k)}{@render node(k, c, depth + 1)}{/each}
        {#if entries.length > 500}<div class="meta">{tn("preview.more", entries.length - 500)}</div>{/if}
      </div>
    </details>
  {:else}
    <div class="leaf">{#if key !== null}<span class="k">{key}</span>: {/if}<span class="v {v === null ? 'null' : typeof v}">{typeof v === "string" ? JSON.stringify(v) : String(v)}</span></div>
  {/if}
{/snippet}

{#snippet grid(rows)}
  <div class="table-wrap">
    <table class="sheet">
      <tbody>
        {#each rows.slice(0, 201) as row, i (i)}
          <tr>{#each row as c, j (j)}{#if i === 0}<th>{c}</th>{:else}<td>{c}</td>{/if}{/each}</tr>
        {/each}
      </tbody>
    </table>
  </div>
{/snippet}

<!-- Page n of count, with the buttons before and after: a TIFF's pages, a comic's. -->
{#snippet pager(n, count, go)}
  <div class="pager" role="group" aria-label={t("facts.pages")}>
    <button class="render" disabled={n <= 0} title={t("preview.previous_page")} aria-label={t("preview.previous_page")} onclick={() => go(n - 1)}>‹</button>
    <span>{t("preview.page_of", { n: num(n + 1), count: num(count) })}</span>
    <button class="render" disabled={n >= count - 1} title={t("preview.next_page")} aria-label={t("preview.next_page")} onclick={() => go(n + 1)}>›</button>
  </div>
{/snippet}

<!-- Closes the preview, as Esc does. -->
{#snippet closer()}
  <button class="close" title={t("preview.close", { key: "Esc" })} aria-label={t("preview.close", { key: "Esc" })} onclick={() => (ui.showPreview = false)}>×</button>
{/snippet}

<aside class="preview" aria-label={t("action.toggle_preview")}>
  {#if kind === "output"}
    <header>
      <span class="icon">{"\u{f120}"}</span>
      <div class="title"><b>{output.title}</b><small>{t("preview.command_output")}</small></div>
      <button class="close" title={t("preview.close_output")} aria-label={t("preview.close_output")} onclick={onclearoutput}>×</button>
    </header>
    <pre class="body mono">{output.text || t("preview.no_output")}</pre>
  {:else if !e}
    <header class="bare">{@render closer()}</header>
    <p class="empty">{t("preview.nothing_selected")}</p>
  {:else}
    <header>
      <span class="icon big" style:color={e.icon.color || "var(--directory-fg)"}>{e.icon.glyph}</span>
      <div class="title">
        <b title={e.name}>{e.name}</b>
        <small>
          {#if e.is_dir}{pane.sizes[e.path] !== undefined ? size(pane.sizes[e.path]) : t("preview.folder")}{:else}{size(e.size)}{/if}
          · <span class="age" style:background={ageColor(e.modified, ui.cfg.looks[ui.theme])}>{age(e.modified)}</span>
          <span class="when">{date(e.modified)}</span>
        </small>
      </div>
      {#if hasDiff}
        <div class="modes" role="group" aria-label={t("preview.git")}>
          <button class:on={!showDiff} onclick={() => (ui.previewDiff = false)}>{t("preview.file")}</button>
          <button class:on={showDiff} onclick={() => ((ui.previewDiff = true), (ui.previewBlame = false))} title={t(inSnapshot ? "zfs.diff_tip" : inHistory ? "history.diff_tip" : "preview.changes_against_head")}>{t("preview.diff")}</button>
        </div>
      {/if}
      {#if canBlame}
        <div class="modes">
          <button class:on={blaming} title={t("blame.tip", { key: keyOf("blame") })} onclick={() => ((ui.previewBlame = !blaming), (ui.previewDiff = false))}>{t("blame.button")}</button>
        </div>
      {/if}
      {#if !diffing && kind === "bom"}
        <div class="modes" role="group" aria-label={t("preview.show")}>
          <button class:on={!source && ui.previewSource !== "sunburst"} onclick={() => (ui.previewSource = false)}>{t("preview.tree")}</button>
          <button class:on={ui.previewSource === "sunburst"} onclick={() => (ui.previewSource = "sunburst")}>{t("bom.sunburst")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
      {:else if !diffing && kind === "provenance"}
        <div class="modes" role="group" aria-label={t("preview.show")}>
          <button class:on={!source && !statement} onclick={() => (ui.previewSource = false)}>{t("provenance.flow")}</button>
          <button class:on={statement} onclick={() => (ui.previewSource = "statement")}>{t("provenance.statement")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
      {:else if !diffing && (geoSource || ((kind === "geo" || kind === "gpx") && isGeoText(e.name)) || kind === "scad")}
        <!-- GeoJSON, KML, GPX: the map of their shapes, or their text; a model, or its code. -->
        <div class="modes" role="group" aria-label={t("preview.show")}>
          <button class:on={!source} onclick={() => (ui.previewSource = false)}>{isScad(e.name) ? t("preview.rendered") : t("geo.map")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
      {:else if !diffing && ["markdown", "mermaid", "data", "calendar", "contacts", "graphviz", "asciidoc", "html"].includes(kind)}
        <div class="modes" role="group" aria-label={t("preview.show")}>
          <button class:on={!source} onclick={() => (ui.previewSource = false)}>{kind === "data" ? t("preview.tree") : t("preview.rendered")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
      {/if}
      {@render closer()}
    </header>

    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="body" class:flush={(kind === "bom" || kind === "chess" || kind === "go" || (kind === "provenance" && !statement)) && !source && !diffing} class:logs={!!logPath && logPath === e.path && !diffing} onclick={linkClick} bind:clientWidth={bodyW} bind:clientHeight={bodyH}>
      {#if arm !== "legacy"}
        <!-- A plugin's own web page, from its package's web/ folder, sealed; its messages go to its session. -->
        {#snippet pluginWeb()}{#if opened.web?.url}<SealedFrame opened={opened.web} title={e.name} onmessage={(d, reply) => typeof d.message === "string" && invoke("preview_event", { id: opened.id, event: { message: d.message } }).then((r) => r?.next === "reply" && reply({ reply: r.text }), () => {})} />{:else if opened.web?.error}<p class="more">{opened.web.error}</p>{/if}{/snippet}
        {#key opened.id}<Blocks {opened} title={e.name} web={opened.plugin ? pluginWeb : null} />{/key}
      {:else}
      {#if kind === "online"}
        <p class="more">{"\u{f0c2}"} <b>{t("preview.online")}</b> {t("preview.online_hint", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>
        <button class="render" onclick={() => { const path = raw.path; invoke("cloud_fetch", { path }).then(() => fetched.push(path)); }}>{t("preview.online_download")}</button>
      {:else if kind === "locked"}
        <p class="more">{t(asked === raw.path ? "archive.locked_again" : "archive.preview_locked")} <button class="link" onclick={() => unlock(raw.path, () => ((asked = lockedAt), (lockedAt = ""), tries++))}>{t("archive.preview_unlock")}</button></p>
      {:else if kind === "in-archive"}
        {#if peeked.error.includes(LOCKED)}
          <p class="more">{t("archive.preview_locked")} <button class="link" onclick={() => unlock()}>{t("archive.preview_unlock")}</button></p>
        {:else if peeked.error}
          <p class="more">{peeked.error}</p>
        {:else if pane.history}
          <p class="more">{t("history.preview_opening")}</p>
        {:else}
          <p class="more">{t("archive.preview_opening", { archive: basename(pane.archive) })}</p>
        {/if}
      {:else if blaming}
        {#if blamed?.error}
          <p class="more">{blamed.error}</p>
        {:else if !blamed?.rows}
          <p class="more">{t("blame.reading")} <button class="link" onclick={() => invoke("git_lines_cancel")}>{t("blame.stop")}</button></p>
        {:else}
          <p class="more">{t("blame.click_hint", { key: keyOf("line_history") })}</p>
          <div class="blamed mono">
            {#each blamed.rows as r, i (i)}
              <button class="who" class:new={!r.who?.hash} title={r.who?.hash ? `${r.who.subject}\n${t("blame.history_tip")}` : t("blame.not_committed")} onclick={() => lineHistory(blamed.path, null, i, i)}>{r.who?.margin ?? ""}</button><span class="ln">{r.text}</span>
            {/each}
          </div>
          {#if blamed.cut}<p class="more">{t("blame.cut_gui")}</p>{/if}
        {/if}
      {:else if own && !diffing}
        <h2 class="book">{own.title}</h2>
        <div class="own-actions">
          <button class="render" onclick={() => (ui.modal = { kind: "settings", section: "disk" })}>{t("disk.open_settings")}</button>
          {#if own.live}<button class="render danger" onclick={clearOwn} onblur={() => (ownClearing = false)}>{ownClearing ? t("disk.confirm_one", { what: e.path }) : t("disk.clear")}</button>{/if}
        </div>
        {#if ownSaid}<p class="more">{ownSaid}</p>{/if}
        {#each own.sections as sec, i (i)}
          {#if i}<h3>{sec.title}</h3>{/if}
          <table class="own-table">
            <tbody>
              {#each sec.rows as [label, value], j (j)}<tr><td class:mono={!value || label.includes("/") || label.includes("\\")}>{label}</td><td>{value}</td></tr>{/each}
            </tbody>
          </table>
        {/each}
      {:else if diffing}
        {#if html}<pre class="mono code"><code class="hljs">{@html html}</code></pre>{/if}
      {:else if kind === "bom" && BomView && !source}
        <BomView path={e.path} onfail={(err) => direct && (err.includes(LOCKED) ? (lockedAt = raw.path) : needsCopy(raw.path))} />
      {:else if kind === "chess" && ChessView}
        <ChessView path={e.path} onfail={() => inside && needsCopy(raw.path)} />
      {:else if kind === "netron" && NetronView}
        <!-- The model's facts first, then its graph. -->
        {#if facts.length}<dl class="facts">{#each facts as [k, v] (k)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>{/if}
        {#key e.path}<NetronView path={e.path} dir={e.is_dir} />{/key}
      {:else if kind === "go" && GoView}
        <GoView path={e.path} onfail={() => inside && needsCopy(raw.path)} />
      {:else if kind === "provenance" && ProvenanceView && !source && !statement}
        <ProvenanceView path={e.path} onfail={(err) => direct && (err.includes(LOCKED) ? (lockedAt = raw.path) : needsCopy(raw.path))} />
      {:else if kind === "provenance" && !source}
        {#if tree !== undefined}<div class="tree">{@render node(null, tree, 0)}</div>{:else}<p class="more">{t("provenance.reading")}</p>{/if}
      {:else if kind === "bom" || kind === "provenance"}
        {#if html}<pre class="mono code"><code class="hljs">{@html html}</code></pre>{:else}<pre class="mono">{text}</pre>{/if}
        {#if truncated}<p class="more">{t("preview.showing_first", { size: size(LIMIT) })}</p>{/if}
      {:else if tree !== undefined}
        <div class="tree">{@render node(null, tree, 0)}</div>
      {:else if logPath && logPath === e.path && !diffing}
        <LogView path={logPath} onfail={() => inside && needsCopy(logPath)} />
      {:else if cards?.events}
        <ul class="cards">
          {#each cards.events as ev, i (i)}
            <li><b>{ev.title}</b><small>{ev.start}{ev.end ? ` – ${ev.end}` : ""}{ev.where ? ` · ${ev.where}` : ""}</small>{#if ev.note}<p>{ev.note}</p>{/if}</li>
          {:else}<li>{t("preview.no_events")}</li>{/each}
        </ul>
      {:else if cards?.people}
        <ul class="cards">
          {#each cards.people as c, i (i)}
            <li><b>{c.name ?? t("preview.no_name")}</b>{#if c.org || c.title}<small>{[c.title, c.org].filter(Boolean).join(", ")}</small>{/if}
              {#each c.email as m (m)}<p>{m}</p>{/each}{#each c.tel as n (n)}<p>{n}</p>{/each}</li>
          {:else}<li>{t("preview.no_contacts")}</li>{/each}
        </ul>
      {:else if backend?.error}
        <p class="more">{backend.error}</p>
      {:else if backend?.sqlite}
        <table class="sheet db">
          <tbody>
            <tr><th>{t("preview.db_table")}</th><th>{t("preview.db_rows")}</th></tr>
            {#each backend.sqlite as tb (tb.name)}
              <tr>
                <td><details open={backend.sqlite.length <= 3}><summary>{tb.kind === "view" ? t("preview.view", { name: tb.name }) : tb.name}</summary><pre class="mono">{tb.sql}</pre>{#if tb.sample.length > 1}{@render grid(tb.sample)}{/if}</details></td>
                <td class="num">{tb.rows != null ? num(tb.rows) : "–"}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else if backend?.epub}
        {#if backend.epub.title}<h2 class="book">{backend.epub.title}</h2>{/if}
        <article class="markdown">{@html clean(backend.epub.html)}</article>
      {:else if backend?.cert}
        {#each backend.cert as c, i (i)}
          <dl class="facts cert">
            <dt>{t("preview.subject")}</dt><dd>{c.subject}</dd>
            <dt>{t("preview.issuer")}</dt><dd>{c.is_ca ? t("preview.ca", { name: c.issuer }) : c.issuer}</dd>
            <dt>{t("preview.valid")}</dt><dd>{c.not_before} – {c.not_after}</dd>
            <dt>{t("preview.expires")}</dt>
            <dd class:bad={c.expires_in < 0} class:warn={c.expires_in >= 0 && c.expires_in < 30 * 86400}>
              {c.expires_in < 0 ? tn("preview.expired_ago", -days(c.expires_in)) : tn("preview.expires_in", days(c.expires_in))}
            </dd>
            {#if c.names.length}<dt>{t("preview.names")}</dt><dd>{c.names.join(", ")}</dd>{/if}
            <dt>{t("preview.serial")}</dt><dd class="mono">{c.serial}</dd>
          </dl>
        {/each}
      {:else if backend?.mail}
        <dl class="facts">
          <dt>{t("preview.subject")}</dt><dd><b>{backend.mail.subject}</b></dd>
          <dt>{t("preview.from")}</dt><dd>{backend.mail.from}</dd>
          <dt>{t("preview.to")}</dt><dd>{backend.mail.to}</dd>
          <dt>{t("preview.date")}</dt><dd>{backend.mail.date}</dd>
          {#if backend.mail.attachments.length}
            <dt>{t("preview.attachments")}</dt><dd>{#each backend.mail.attachments as [n, sz], i (i)}<div>{n} ({size(sz)})</div>{/each}</dd>
          {/if}
        </dl>
        <pre class="mail">{backend.mail.text}</pre>
      {:else if backend?.plist}
        <pre class="mono code"><code class="hljs">{@html highlight(backend.plist, "xml")}</code></pre>
      {:else if conv}
        <div class="engines" role="group" aria-label={t("preview.render_with")}>
          {#each conv.engines as en (en.id)}
            <button class:on={engineOf(conv)?.id === en.id} disabled={!en.available || conv.status === "running"} title={en.note} onclick={() => renderConv(en.id)}>{en.label}</button>
          {/each}
        </div>
        {#if rich?.slides && conv.status !== "done"}
          <!-- The deck at once; LibreOffice's exact rendering takes its place when it is ready. -->
          {#if conv.status === "running"}<p class="more">{t("preview.exact_coming", { engine: engineOf(conv)?.label })}</p>{/if}
          {#if conv.status === "error"}<p class="more">{conv.error.split("\n")[0]}</p>{/if}
          <!-- Waiting for a click: a container whose image is not pulled yet never starts by itself. -->
          {#if conv.status === "idle" && engineOf(conv)}<p class="more"><button class="render" onclick={() => renderConv()}>{t(conv.verb)}</button> {engineOf(conv)?.note}</p>{/if}
          <div class="slides">
            {#each rich.slides as s, i (i)}<div class="slide">{@html s}</div>{/each}
          </div>
        {:else if conv.engines[0]?.id === "off:"}
          <!-- Off for this kind in Settings → Previews → Preview tools. -->
          <p class="more">{conv.engines[0].note} <button class="render" onclick={() => (ui.modal = { kind: "settings", section: "preview_tools" })}>{t("preview.settings")}</button></p>
        {:else if wouldOf(conv)}
          <!-- Nothing shows it without an install or a download: what would, with both ways. -->
          {@const w = wouldOf(conv)}
          <p class="more">{w.text}</p>
          {#if w.note}<p class="more">{w.note}</p>{/if}
          <p class="more">
            {#if w.install}{t("install.with")} <CopyLine line={w.install} />{/if}
            {#if w.pull}<button class="render" onclick={() => renderConv(w.pull.id)}>{t("ptools.pull", { size: w.pull.size ? ` (${w.pull.size})` : "" })}</button>{/if}
            <button class="render" onclick={() => (ui.modal = { kind: "settings", section: ui.cfg.settings.preview_container === "off" ? "preview_container" : "preview_tools" })}>{t("preview.settings")}</button>
          </p>
        {:else if conv.status === "idle"}
          <button class="render" onclick={() => renderConv()}>{t(conv.verb)}</button>
          <p class="more">{engineOf(conv)?.note}</p>
        {:else if conv.status === "running"}
          <p class="more">{t("preview.rendering_with", { engine: engineOf(conv)?.label })}</p>
          {#if pulling}
            <p class="more mono">{pulling.text}</p>
            <!-- Ends the download; the run then says it was stopped, with Try again. -->
            <button class="render" onclick={() => invoke("pull_stop", { image: pulling.image })}>{t("searchable.stop")}</button>
          {/if}
        {:else if conv.status === "error"}
          <pre class="diagram-error mono">{conv.error}</pre>
          <button class="render" onclick={() => renderConv()}>{t("common.try_again")}</button>
        {:else if conv.result?.kind === "pdf"}
          {#if conv.result.instead}<p class="more">{conv.result.instead}</p>{/if}
          {#if conv.result.note}<details class="note"><summary>{t("preview.built_with_errors")}</summary><pre class="mono">{conv.result.note}</pre></details>{/if}
          <iframe class="pdf" src={convertFileSrc(conv.result.file) + "#zoom=page-width"} title={e.name}></iframe>
        {:else if conv.result?.kind === "png"}
          <!-- ffmpeg's frame or waveform, or a photo ImageMagick or ffmpeg drew (`media`). -->
          {#if kind === "video_other" || kind === "audio_other"}<p class="more">{t(kind === "video_other" ? "media.frame_note" : "media.wave_note", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>{/if}
          <div class="media" class:checker={!["video_other", "audio_other"].includes(kind)}><img src={convertFileSrc(conv.result.file)} alt={e.name} /></div>
        {:else if conv.result?.kind === "svg"}
          <!-- Hidden until loaded: WebKit paints an SVG <img> that is still loading its @font-face
               fonts (D2's) without its text, and does not paint it again when they arrive (#882). -->
          {#key conv.result.file}<div class="media svg"><img class="loading" src={convertFileSrc(conv.result.file)} alt={e.name} onload={(ev) => ev.currentTarget.classList.remove("loading")} onerror={(ev) => ev.currentTarget.classList.remove("loading")} /></div>{/key}
        {:else if conv.result?.kind === "html"}
          <article class="markdown">{@html clean(conv.result.text)}</article>
        {:else if conv.result?.kind === "json"}
          {@render grid(jsonTable(conv.result.text))}
        {:else if conv.result?.kind === "ebook"}
          {@const b = conv.result.book}
          <!-- calibre's EPUB of the book: its cover, title and authors, then its first chapter. -->
          <div class="ebook">
            {#if conv.result.file}<img class="cover" src={convertFileSrc(conv.result.file)} alt={t("preview.cover", { name: b.title || e.name })} />{/if}
            <div>
              {#if b.title}<h2 class="book">{b.title}</h2>{/if}
              {#if b.authors}<p class="more">{b.authors}</p>{/if}
              <p class="more"><button class="render" onclick={() => convertEbook([e.path])}>{t("action.convert_ebook")}</button></p>
            </div>
          </div>
          {#if b.html}<article class="markdown">{@html clean(b.html)}</article>{:else}<p class="more">{t("err.no_readable_chapter")}</p>{/if}
        {/if}
      {:else if rich?.parquet}
        <p class="more">{t("preview.parquet_summary", { rows: tn("preview.rows", rich.parquet.rows), columns: tn("preview.columns", rich.parquet.schema.length) })}</p>
        {@render grid(rich.parquet.table)}
        <details class="schema">
          <summary>{t("preview.schema")}</summary>
          {@render grid([[t("preview.column"), t("preview.type"), t("preview.repetition")], ...rich.parquet.schema])}
        </details>
      {:else if rich?.slides}
        <div class="slides">
          {#each rich.slides as s, i (i)}<div class="slide">{@html s}</div>{/each}
        </div>
      {:else if rich?.drawio !== undefined}
        <!-- Export: draw.io itself makes a PNG or SVG of each page, or one PDF, next to the file. -->
        <p class="more">
          {t("export.export_as")}
          {#each ["png", "svg", "pdf"] as f (f)}<button class="render" title={t(`export.op.drawio_${f}`)} onclick={() => makeExport(false, `drawio_${f}`, [e.path])}>{f.toUpperCase()}</button> {/each}
          <kbd>{ui.cfg.actions.drawio_export?.[1] ?? ""}</kbd>
        </p>
        {#if rich.pages.length > 1}
          <div class="tabs drawio-tabs" role="tablist">
            {#each rich.pages as name, i (i)}
              <button role="tab" aria-selected={drawioPage === i} class:on={drawioPage === i} onclick={() => showPage(i)}>{name || t("export.page", { n: i + 1 })}</button>
            {/each}
          </div>
        {/if}
        {#if drawioError}<p class="more">{drawioError}</p>{/if}
        <div class="drawio" data-shown={drawioShown || undefined}>
          {#key rich.drawio}<SealedFrame viewer="drawio" title={e.name} onmessage={(m, reply) => drawioMessage(m, reply, rich.drawio)} failed={(err) => (drawioError = err)} />{/key}
        </div>
      {:else if kind === "image"}
        <div class="media checker"><img src={src(e.path)} alt={e.name} onerror={() => direct && failed(e.path)} /></div>
      {:else if kind === "picture"}
        {#if pic?.error}
          <p class="more">{pic.error}</p>
        {:else if pic}
          {#if pic.pages > 1}{@render pager(picPage, pic.pages, (p) => (picAt = { path: e.path, page: p }))}{/if}
          <div class="media checker"><img src={convertFileSrc(pic.file)} alt={e.name} /></div>
        {/if}
      {:else if kind === "comic"}
        {#if comic?.error}
          <p class="more">{comic.error}</p>
        {:else if comic && !comic.pages.length}
          <p class="more">{t("preview.comic_empty")}</p>
        {:else if comic}
          {@const n = Math.min(comicPage, comic.pages.length - 1)}
          {@render pager(n, comic.pages.length, (p) => (comicAt = { path: e.path, page: p }))}
          {#if comicShown?.error}
            <p class="more">{comicShown.error}</p>
          {:else if comicShown}
            <div class="media checker"><img src={comicShown.url} alt={comicShown.inner} onerror={() => comicCopy(comicShown)} /></div>
          {/if}
          <p class="more">{t("preview.comic_open", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>
        {/if}
      {:else if kind === "tracker"}
        <p class="more">{t("preview.tracker", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>
        {#if tracker?.names.length}
          <h3>{t("facts.sample_names")}</h3>
          <ul class="archive mono">
            {#each tracker.names as n, i (i)}<li><span>{n}</span></li>{/each}
          </ul>
        {/if}
      {:else if (kind === "video" || kind === "audio") && ui.cfg.media_missing}
        <!-- Showing a player without GStreamer's plugins would take the whole page down. -->
        <p class="more">{ui.cfg.media_missing} <button class="link" onclick={() => invoke("open_path", { path: e.path })}>{t("preview.media_open")}</button></p>
      {:else if kind === "gpx"}
        {#if gpxMap?.file?.error}<p class="more">{gpxMap.file.error}</p>{:else if gpxMap?.file}<div class="media svg"><img src={convertFileSrc(gpxMap.file)} alt={e.name} /></div>{/if}
      {:else if kind === "video"}
        <div class="media">
          <!-- svelte-ignore a11y_media_has_caption -->
          <!-- A codec the web view lacks: a frame of it instead, with MP4 offered (`media`). -->
          <video src={src(e.path)} controls preload="metadata" poster={still?.path === e.path ? convertFileSrc(still.file) : undefined} onerror={() => (direct ? failed(e.path, undefined, true) : (sniffed = { path: e.path, kind: "video_other" }))}></video>
        </div>
      {:else if kind === "audio"}
        {#if still?.path === e.path}<div class="media wave"><img src={convertFileSrc(still.file)} alt={t("media.waveform")} /></div>{/if}
        <div class="media"><audio src={src(e.path)} controls preload="metadata" onerror={() => (direct ? failed(e.path, undefined, true) : (sniffed = { path: e.path, kind: "audio_other" }))}></audio></div>
      {:else if kind === "pdf"}
        <!-- Make PDF searchable: offered on every PDF, said why on one without text (a scan). -->
        {#if !direct}<p class="more">{#if scanned === e.path}{t("preview.scanned")} {/if}<button class="render" onclick={() => makeSearchable([e.path])}>{t("action.searchable_pdf")}</button> <kbd>{ui.cfg.actions.searchable_pdf?.[1] ?? ""}</kbd></p>{/if}
        <iframe class="pdf" src={src(e.path) + "#zoom=page-width"} title={e.name}></iframe>
      {:else if kind === "disk_image"}
        {#if disk?.error}
          <p class="more">{disk.error}</p>
        {:else if disk}
          {#if disk.known}
            <dl class="facts">
              {#each disk.lines as [k, v] (k)}<dt>{k}</dt><dd>{v}</dd>{/each}
            </dl>
          {:else}
            <p class="more">{t("disk_image.unknown")}</p>
          {/if}
          <DiskNext next={disk.next} />
          {#if disk.opens && archive?.error}
            <p class="more">{archive.error}</p>
          {:else if disk.opens && archive}
            <p class="more">{tn(archive.more ? "preview.archive_more" : "preview.archive", archive.entries.length)}</p>
            <ul class="archive mono">
              {#each archive.entries as a (a.name)}
                <li class:dir={a.is_dir}><span>{a.name}</span>{#if !a.is_dir}<span class="sz">{size(a.size)}</span>{/if}</li>
              {/each}
            </ul>
          {/if}
        {/if}
      {:else if kind === "archive"}
        {#if archive?.error?.includes(LOCKED)}
          <!-- A 7z with its names locked too: nothing to list without the password. -->
          <p class="more">{t("archive.preview_locked")} <button class="link" onclick={() => { const cur = e; unlock(cur.path, () => listArchive(cur)); }}>{t("archive.preview_unlock")}</button></p>
        {:else if archive?.error}
          <p class="more">{archive.error}</p>
        {:else if archive}
          <!-- A mailbox opens like a folder of its messages, read-only. -->
          {#if /\.mbox$/i.test(e.name) || archive.image}<p class="more">{t("disk_image.next_open", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>{/if}
          <p class="more">{tn(archive.more ? "preview.archive_more" : "preview.archive", archive.entries.length)}</p>
          <ul class="archive mono">
            {#each archive.entries as a (a.name)}
              <li class:dir={a.is_dir}><span>{a.name}</span>{#if !a.is_dir}<span class="sz">{size(a.size)}</span>{/if}</li>
            {/each}
          </ul>
        {/if}
      {:else if kind === "html" && page && !source}
        <!-- No allow-scripts: the page runs nothing. It keeps its origin, the file protocol's, which
             alone may load its stylesheets and pictures (WebKit refuses them to a frame of none);
             the protocol's policy holds it to its own folder and away from the web. -->
        <iframe class="page" sandbox="allow-same-origin" src={page} title={e.name}></iframe>
      {:else if ["markdown", "mermaid", "graphviz", "asciidoc"].includes(kind) && html && !source}
        {#if kind === "asciidoc"}
          <!-- Build PDF: Asciidoctor PDF writes it next to the document. -->
          <p class="more"><button class="render" onclick={() => makeExport(true, "adoc_pdf", [e.path])}>{t("export.go_adoc")}</button> <kbd>{ui.cfg.actions.adoc_pdf?.[1] ?? ""}</kbd></p>
        {/if}
        <article class="markdown">{@html html}</article>

      {:else if ["markdown", "mermaid", "graphviz", "asciidoc"].includes(kind) && html}
        <pre class="mono code"><code class="hljs">{@html html}</code></pre>
      {:else if rich?.error}
        <p class="more">{rich.error}</p>
      {:else if rich?.html !== undefined}
        <article class="markdown {kind}">{@html rich.html}</article>
      {:else if rich?.family}
        <div class="font" style:font-family="'{rich.family}'">
          <p style:font-size="2.6em">{t("preview.font_sample1")}</p>
          <p style:font-size="1.6em">{t("preview.font_sample2")}</p>
          <p style:font-size="1.1em">ABCDEFGHIJKLMNOPQRSTUVWXYZ<br />abcdefghijklmnopqrstuvwxyz<br />0123456789 &amp;@#$%*(){"{}"}[]&lt;&gt;?!</p>
          <p style:font-size="0.85em">{t("preview.font_sample3")}</p>
        </div>
      {:else if rich?.sheet}
        {#if rich.sheet.names.length > 1}
          <div class="modes sheets" role="group" aria-label={t("preview.sheet")}>
            {#each rich.sheet.names as n (n)}<button class:on={n === sheetName} onclick={() => (sheetName = n)}>{n}</button>{/each}
          </div>
        {/if}
        <!-- The first row is the header: 200 rows under it. -->
        {@render grid(rows)}
        {#if rows.length > 201}<p class="more">{tn("preview.first_rows", 200)}</p>{/if}
      {:else if kind === "plugin"}
        <p class="more">{opened.path === e.path && opened.error ? opened.error : t("plugins.reading")}</p>
      {:else if kind === "text"}
        {#if html}
          <pre class="mono code"><code class="hljs">{@html html}</code></pre>
        {:else}
          <!-- A binary file's facts (a part of a split archive) above its hex dump, not under it. -->
          {#if binary && facts.length}<dl class="facts">{#each facts as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>{/if}
          <pre class="mono" class:hex={binary}>{text}</pre>
        {/if}
        {#if truncated}<p class="more">{t("preview.showing_first", { size: size(binary ? HEX_LIMIT : LIMIT) })}</p>{/if}
      {:else if kind === "folder"}
        <dl class="facts">
          {#if summary}
            <dt>{t("preview.contents")}</dt><dd>{t("preview.contents_value", { folders: tn("preview.folders", summary.folders), files: tn("preview.files", summary.files) })}</dd>
            <dt>{t("preview.files_here")}</dt><dd>{size(summary.bytes)}</dd>
            {#if summary.newest}<dt>{t("preview.newest")}</dt><dd>{date(summary.newest)} ({age(summary.newest)})</dd>{/if}
          {/if}
          <dt>{t("preview.total_size")}</dt>
          <dd>
            {#if pane.sizes[e.path] !== undefined}{size(pane.sizes[e.path])}{:else}<button class="link" onclick={calcSize}>{t("preview.calculate")}</button>{/if}
            <!-- Where those bytes go: Space, the treemap. -->
            {#if !pane.archive && !pane.history && !pane.snapshot && !pane.package}· <button class="link" title={t("space.preview_tip")} onclick={() => openSpace(tab(), e.path)}>{"\u{f200}"} {t("space.open")}</button> <kbd>{ui.cfg.actions.space_view?.[1] ?? ""}</kbd>{/if}
          </dd>
          {#if pane.git}<dt>{t("preview.git")}</dt><dd class="git">{pane.git.prompt}</dd>{/if}
        </dl>
      {/if}
      {#if (pane.git || pane.history) && e.name !== ".."}
        <!-- Git: the last commit that changed it, and the way into its history. -->
        <dl class="facts extra">
          {#if last !== undefined}
            <dt>{t("history.last_commit")}</dt>
            <dd title={last ? `${last.hash} · ${last.subject}` : ""}>{#if last}{date(last.time)} ({age(last.time)}) · {last.author}<br /><span class="mono">{last.hash}</span> {last.subject}{:else}{t("history.older")}{/if}</dd>
          {/if}
          {#if pane.git && !pane.history}
            <dt>{t("preview.git")}</dt>
            <dd><button class="link" onclick={() => openHistory()}>{"\u{f1da}"} {t("history.open", { name: e.name })}</button> <kbd>{ui.cfg.actions.history?.[1] ?? ""}</kbd></dd>
            <dd><button class="link" onclick={() => openGitView()}>{"\u{e725}"} {t("action.branches")}</button> <kbd>{ui.cfg.actions.branches?.[1] ?? ""}</kbd> · <button class="link" onclick={() => openGitView(true)}>{t("action.worktrees")}</button> <kbd>{ui.cfg.actions.worktrees?.[1] ?? ""}</kbd>
              <!-- Commit, push, pull: the handoff to the user's own git tool. -->
              · <button class="link" onclick={() => openGitConfig()}>{t("action.git_config")}</button> <kbd>{ui.cfg.actions.git_config?.[1] ?? ""}</kbd>
              · <button class="link" onclick={() => gitTool()}>{t("action.git_tool")}</button> <kbd>{ui.cfg.actions.git_tool?.[1] ?? ""}</kbd></dd>
            <!-- The only two that contact the remote, and only when clicked. -->
            <dd>{#if pane.git.fetches}<button class="link" onclick={() => remoteRun("fetch")}>{t("action.fetch")}</button> <kbd>{ui.cfg.actions.fetch?.[1] ?? ""}</kbd> · {/if}<button class="link" onclick={() => remoteRun("pull")}>{t("action.pull")}</button> <kbd>{ui.cfg.actions.pull?.[1] ?? ""}</kbd></dd>
          {/if}
          {#if pane.history?.view === "branches" && !pane.history.commit}
            <!-- A branch of the list: switched to, or a new one from it. -->
            <dt>{t("preview.git")}</dt>
            <dd><button class="link" onclick={() => switchBranch()}>{t("action.switch_branch")}</button> <kbd>{ui.cfg.actions.switch_branch?.[1] ?? ""}</kbd> · <button class="link" onclick={() => newBranch()}>{t("action.new_branch")}</button></dd>
          {/if}
        </dl>
      {/if}
      {#if !e.is_dir && !inside && !pane.snapshot && !pane.package && (isMedia(e.name) || isEditable(e.name) || isScad(e.name) || isKicad(e.name) || kind === "geo" || kind === "gpx" || geoSource || geoTiff)}
        <!-- ffmpeg's, ImageMagick's, GDAL's and OpenSCAD's work on it: offered under every video, song, photo, geodata and model. -->
        {@const program = isKicad(e.name) ? 4 : isScad(e.name) ? 3 : kind === "geo" || kind === "gpx" || geoSource || geoTiff ? 2 : isEditable(e.name) ? 1 : 0}
        {@const act = ["convert_media", "edit_pictures", "convert_geodata", "export_model", "export_kicad"][program]}
        <p class="more"><button class="render" onclick={() => convertMedia(program, [e.path])}>{t(`action.${act}`)}</button>{#if ui.cfg.actions[act]?.[1]} <kbd>{ui.cfg.actions[act][1]}</kbd>{/if}</p>
      {/if}
      {#if e && !e.is_dir && isSpeech(e.name) && !pane.archive}
        <!-- Its transcript, or Transcribe speech: done, under way, waiting, or given up. -->
        <section class="transcript">
          <h3>{t("whisper.transcript")}</h3>
          {#if heard?.failed}
            <p class="more err">{t("whisper.failed", { why: heard.text })}</p>
          {:else if heard && !heard.finished}
            <p class="more">{heard.place ? t("whisper.waiting", { n: heard.place }) : t("whisper.so_far", { time: clock(heard.done) })}</p>
          {/if}
          {#if heard?.text && !heard.failed}
            <pre class="transcript-text">{heard.text}</pre>
          {/if}
          {#if !heard || heard.failed}
            <p class="more"><button class="render" onclick={() => transcribe([e.path])}>{t("action.transcribe")}</button> <kbd>{ui.cfg.actions.transcribe?.[1] ?? ""}</kbd></p>
          {/if}
        </section>
      {/if}
      {#if facts.length && kind !== "netron" && !(kind === "text" && !html && binary)}
        <dl class="facts extra">
          {#each facts as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}
        </dl>
      {/if}
      {/if}
    </div>

    <!-- Notes belong to folders on disk: none inside an archive or a history. -->
    {#if !pane.archive && !pane.history}
    <section class="notes">
      <label for="notes">{"\u{f249}"} {notesDir === pane.dir ? t("preview.notes_here") : t("preview.notes_for", { name: e.name })}</label>
      <textarea id="notes" dir="auto" bind:this={noteArea} bind:value={note} onblur={saveNote} placeholder={t("preview.notes_placeholder")}></textarea>
    </section>
    {/if}
  {/if}
</aside>

<style>
  .slides {
    display: grid;
    gap: 10px;
    overflow: auto;
  }
  .slide {
    background: #fff;
    color: #000;
    box-shadow: 0 0 0 1px var(--border-fg);
    overflow: hidden;
    contain: paint;
  }
  .note {
    margin: 0 0 6px;
    color: var(--git-modified-fg);
  }
  .note pre {
    white-space: pre-wrap;
    font-size: 0.85em;
    margin: 4px 0 0;
  }
  /* The page fills the pane (the body is not a flex box, so flex alone did not). */
  .page {
    flex: 1;
    height: 100%;
    min-height: 240px;
    width: 100%;
    border: 0;
    background: #fff;
    border-radius: var(--r);
  }
  .drawio-tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    margin-bottom: 4px;
  }
  .drawio-tabs button {
    font: inherit;
    font-size: 0.85em;
    padding: 2px 10px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r) var(--r) 0 0;
    background: var(--status-bg);
    color: var(--panel-fg);
    cursor: pointer;
  }
  .drawio-tabs button.on {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
  }
  /* Diagrams are drawn for a white page, whatever the theme. Its toolbar's stacking stays
     inside it, under the app's dialogs. */
  .drawio {
    isolation: isolate;
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 240px;
    overflow: hidden;
    background: #fff;
    color: #000;
    border-radius: var(--r);
  }
  .preview {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 0;
    background: var(--preview-bg);
    color: var(--preview-fg);
    border-radius: var(--r);
    border: 1px solid var(--border-fg);
    overflow: hidden;
    box-sizing: border-box;
  }
  /* A date and its time are not split over two lines. */
  .when {
    white-space: nowrap;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 14px;
    border-bottom: 1px solid var(--border-fg);
  }
  .icon {
    font-family: var(--icon-font);
    font-size: 1.4em;
  }
  /* A box of its own: some icons (an open folder) are drawn wider than they advance. */
  .icon.big {
    font-size: 2.2em;
    flex: none;
    min-width: 1.25em;
    text-align: center;
  }
  .title {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  .title b {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 600;
  }
  small {
    color: var(--hidden-fg);
  }
  .age {
    border-radius: var(--r-sm);
    padding: 0 5px;
    color: #fff;
    font-size: 0.9em;
  }
  header.bare {
    justify-content: flex-end;
    border-bottom: 0;
    padding-bottom: 0;
  }
  .close {
    margin-left: auto;
    font: inherit;
    font-size: 1.3em;
    color: inherit;
    background: none;
    border: 0;
    cursor: pointer;
  }
  .body {
    flex: 1;
    overflow: auto;
    min-height: 0;
    padding: 10px 14px;
  }
  /* The log view scrolls its own rows: the body holds it to the pane's height. */
  .body.logs {
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .body.flush {
    display: flex;
    flex-direction: column;
    overflow: hidden;
    padding: 0;
  }
  /* As high as the picture: what is under it (a photo's camera and place) stays in sight. */
  .media {
    display: grid;
    place-items: center;
  }
  .media img,
  .media video {
    max-width: 100%;
    max-height: 60vh;
    border-radius: var(--r);
  }
  /* A song's waveform: as wide as the pane, low, above its player. */
  .media.wave img {
    width: 100%;
    max-height: 120px;
  }
  .pager {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    margin-bottom: 8px;
    font-variant-numeric: tabular-nums;
  }
  .pdf {
    width: 100%;
    height: 100%;
    min-height: 60vh;
    border: 0;
    border-radius: var(--r);
    background: #fff;
  }
  .archive {
    list-style: none;
    padding: 0;
    margin: 6px 0 0;
  }
  .archive li {
    display: flex;
    gap: 12px;
    white-space: nowrap;
  }
  .archive li span:first-child {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .archive .dir {
    color: var(--directory-fg);
  }
  .sz {
    color: var(--hidden-fg);
  }
  .blamed {
    display: grid;
    grid-template-columns: max-content 1fr;
    column-gap: 10px;
    white-space: pre;
    font-size: 0.9em;
  }
  .blamed .who {
    font: inherit;
    text-align: left;
    color: var(--hidden-fg);
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
  }
  .blamed .who:hover {
    color: var(--cursor-fg);
    background: var(--cursor-bg);
  }
  .blamed .who.new {
    color: var(--git-modified-fg);
  }
  .modes {
    display: flex;
    flex: none;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    overflow: hidden;
  }
  .modes button {
    font: inherit;
    font-size: 0.85em;
    color: var(--hidden-fg);
    background: none;
    border: 0;
    padding: 3px 9px;
    cursor: pointer;
  }
  .modes button.on {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
  }
  .modes.sheets {
    flex-wrap: wrap;
    margin-bottom: 8px;
    width: fit-content;
  }
  .markdown :global(.diagram) {
    display: grid;
    place-items: center;
    margin: 10px 0;
    padding: 10px;
    background: color-mix(in srgb, var(--dialog-input-bg) 60%, transparent);
    border-radius: var(--r);
  }
  .markdown :global(.diagram svg) {
    max-width: 100%;
    max-height: 360px;
    height: auto;
  }
  .markdown :global(.diagram-error),
  .notebook :global(.err) {
    color: var(--git-deleted-fg);
    white-space: pre-wrap;
  }
  .notebook :global(.cell) {
    margin: 8px 0;
  }
  .notebook :global(.prompt) {
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.8em;
    color: var(--hidden-fg);
  }
  .notebook :global(pre) {
    white-space: pre-wrap;
  }
  .notebook :global(.out) {
    margin: 4px 0 10px;
    max-width: 100%;
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.9em;
  }
  .docx :global(img) {
    max-width: 100%;
  }
  .font p {
    margin: 0 0 14px;
    line-height: 1.25;
    overflow-wrap: anywhere;
  }
  .table-wrap {
    overflow: auto;
  }
  .sheet {
    border-collapse: collapse;
    font-size: 0.9em;
    font-variant-numeric: tabular-nums;
  }
  .sheet th,
  .sheet td {
    border: 1px solid var(--border-fg);
    padding: 2px 8px;
    white-space: nowrap;
    max-width: 22em;
    overflow: hidden;
    text-overflow: ellipsis;
    text-align: start;
  }
  .sheet th {
    background: var(--dialog-input-bg);
    font-weight: 600;
  }
  .tree {
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.9em;
    line-height: 1.5;
  }
  .tree summary {
    cursor: pointer;
  }
  .tree .kids {
    padding-inline-start: 1.2em;
    border-inline-start: 1px solid color-mix(in srgb, var(--border-fg) 60%, transparent);
    margin-inline-start: 0.3em;
  }
  .tree .k {
    color: var(--directory-fg);
  }
  .tree .meta {
    color: var(--hidden-fg);
  }
  .tree .string {
    color: var(--git-added-fg);
  }
  .tree .number,
  .tree .boolean {
    color: var(--search-hit-fg);
  }
  .tree .null {
    color: var(--hidden-fg);
  }
  .cards {
    list-style: none;
    padding: 0;
    margin: 0;
  }
  .cards li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px 10px;
    margin-bottom: 6px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
  }
  .cards p {
    margin: 0;
    white-space: pre-wrap;
  }
  .db td {
    vertical-align: top;
  }
  .db summary {
    cursor: pointer;
  }
  .db pre {
    white-space: pre-wrap;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
  .num {
    text-align: end !important;
  }
  .book {
    margin: 0 0 8px;
    font-size: 1.1em;
  }
  .ebook {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    margin-bottom: 10px;
  }
  .ebook .cover {
    max-width: 40%;
    max-height: 280px;
    box-shadow: 0 1px 6px #0006;
  }
  .cert {
    margin-bottom: 14px;
  }
  .cert dd,
  .facts dd {
    overflow-wrap: anywhere;
  }
  .bad {
    color: var(--git-deleted-fg);
    font-weight: 600;
  }
  .warn {
    color: var(--git-modified-fg);
    font-weight: 600;
  }
  .mail {
    white-space: pre-wrap;
    font-family: var(--font), var(--scripts);
    margin-top: 12px;
    padding-top: 10px;
    border-top: 1px solid var(--border-fg);
  }
  .facts kbd {
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.8em;
    padding: 1px 6px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border-fg);
  }
  .facts.extra {
    margin-top: 12px;
    padding-top: 10px;
    border-top: 1px solid var(--border-fg);
  }
  .engines {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 10px;
  }
  .engines button,
  .render {
    font: inherit;
    font-size: 0.85em;
    color: var(--panel-fg);
    background: none;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    padding: 3px 10px;
    cursor: pointer;
  }
  .engines button.on {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
    border-color: transparent;
  }
  .engines button:disabled,
  .render:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .render {
    /* the app's own size and the accent's weight, like .primary (looks.css), even inside a .more
       line: dark text on the accent smeared at 0.85em */
    font-size: var(--font-size, 13px);
    font-weight: var(--accent-weight);
    background: var(--accent-bg);
    color: var(--accent-fg);
    border-color: transparent;
    padding: 5px 14px;
  }
  .media.svg img {
    background: #fff;
    border-radius: var(--r);
    padding: 8px;
  }
  .media.svg img.loading {
    visibility: hidden;
  }
  .schema {
    margin-top: 10px;
  }
  .checker {
    background: repeating-conic-gradient(color-mix(in srgb, var(--border-fg) 50%, transparent) 0 25%, transparent 0 50%) 0 0 / 16px 16px;
    border-radius: var(--r);
  }
  .mono {
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.9em;
    margin: 0;
    white-space: pre;
    tab-size: 4;
  }
  /* Code, diffs, text and a document's paragraphs keep their own direction under a right-to-left
     language: each goes the way its first letter does, so English stays left to right. */
  .mono,
  .body :global(pre),
  .body :global(article > *) {
    direction: ltr;
    unicode-bidi: plaintext;
    text-align: start;
  }
  .hex {
    font-size: 0.8em;
  }
  .transcript-text {
    white-space: pre-wrap;
    font-family: var(--mono-font, monospace);
    max-height: 24em;
    overflow: auto;
  }
  .more {
    color: var(--hidden-fg);
    font-size: 0.85em;
  }
  /* A file's own HTML stays inside its box: an element it places "fixed" over the whole window
     is clipped to the preview. Wide content scrolls here instead. */
  .markdown {
    line-height: 1.55;
    contain: paint;
    overflow-x: auto;
  }
  .markdown :global(pre),
  .markdown :global(code) {
    font-family: var(--mono-font), var(--scripts);
    background: var(--dialog-input-bg);
    border-radius: var(--r-sm);
  }
  .markdown :global(pre) {
    padding: 8px;
    overflow: auto;
  }
  .markdown :global(a) {
    color: var(--accent-bg);
  }
  .markdown :global(img) {
    max-width: 100%;
  }
  .markdown :global(table) {
    border-collapse: collapse;
  }
  .markdown :global(td),
  .markdown :global(th) {
    border: 1px solid var(--border-fg);
    padding: 2px 6px;
  }
  .own-table {
    border-collapse: collapse;
    width: 100%;
    table-layout: fixed;
  }
  .own-table td {
    padding: 2px 12px 2px 0;
    vertical-align: top;
    overflow-wrap: anywhere;
  }
  .own-table td.mono {
    white-space: normal;
    word-break: break-all;
  }
  .own-table td:first-child {
    width: 45%;
    color: var(--hidden-fg);
  }
  .own-actions {
    display: flex;
    gap: 8px;
    margin-bottom: 12px;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 6px 14px;
    margin: 0;
  }
  dt {
    color: var(--hidden-fg);
  }
  dd {
    margin: 0;
  }
  .git {
    font-family: var(--icon-font), var(--font), var(--scripts);
    color: var(--git-branch-fg);
  }
  .link {
    font: inherit;
    color: var(--accent-bg);
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
    text-decoration: underline;
  }
  .notes {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 10px 14px 12px;
    border-top: 1px solid var(--border-fg);
  }
  .notes label {
    font-size: 0.85em;
    color: var(--hidden-fg);
    font-family: var(--icon-font), var(--font), var(--scripts);
  }
  textarea {
    font: inherit;
    min-height: 5.5em;
    resize: vertical;
    background: var(--dialog-input-bg);
    color: var(--dialog-input-fg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    padding: 6px 8px;
    outline: none;
  }
  textarea:focus {
    border-color: var(--accent-bg);
  }
  .empty {
    margin: auto;
    color: var(--hidden-fg);
  }
  /* highlight.js tokens, tied to the theme's git/status colors so every theme works */
  .code :global(.hljs-keyword),
  .code :global(.hljs-selector-tag),
  .code :global(.hljs-built_in) { color: var(--symlink-fg); }
  .code :global(.hljs-string),
  .code :global(.hljs-attr) { color: var(--git-added-fg); }
  .code :global(.hljs-number),
  .code :global(.hljs-literal) { color: var(--search-hit-fg); }
  .code :global(.hljs-comment) { color: var(--hidden-fg); font-style: italic; }
  .code :global(.hljs-title),
  .code :global(.hljs-function) { color: var(--directory-fg); }
  .code :global(.hljs-type),
  .code :global(.hljs-class) { color: var(--git-modified-fg); }
  .code :global(.hljs-meta) { color: var(--git-renamed-fg); }
  .code :global(.hljs-addition) { color: var(--git-added-fg); background: color-mix(in srgb, var(--git-added-fg) 12%, transparent); }
  .code :global(.hljs-deletion) { color: var(--git-deleted-fg); background: color-mix(in srgb, var(--git-deleted-fg) 12%, transparent); }
</style>
