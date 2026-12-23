<script>
  import { untrack, onDestroy } from "svelte";
  import { ui, tab, otherTab, item, keyOf, lineHistory, openHistory, openGitView, switchBranch, newBranch, remoteRun, gitTool, openGitConfig, makeSearchable, makeExport, openSpace, convertMedia, resortSoon, convertEbook, transcribe, isSpeech } from "./app.svelte.js";
  import { drawioPages, highlight, highlightOff, loadFont } from "./renderers.js";
  import { invoke, convertFileSrc, basename, size, date, age, ageStyle, previewKind, kindByName, moduleOff, viewerReads, MAX_WHOLE, looksLikeBom, looksLikeProvenance, looksLikeDhtml, sameEntry, LOCKED, NEEDS_COPY, diskSeen, isMedia, isEditable, isGeoText, isScad, isKicad } from "./lib.js";
  import { NetronView } from "./views.js";
  import SealedFrame from "./SealedFrame.svelte";
  import CopyLine from "./CopyLine.svelte";
  import Blocks from "./Blocks.svelte";
  import { entered, frameFocus, usedInside, userIn } from "./blocks.js";
  import DocsFrame from "./DocsFrame.svelte";
    import { t, tn, num } from "./i18n.svelte.js";

  /** Set by App when the command output should show here instead of the file. */
  let { output = null, onclearoutput, notesFocus = false, onnotesfocused } = $props();
  const chip = (m) => (ui.cfg.gui.age_colours ? ageStyle(m, ui.cfg.themes[ui.theme]) : "");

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
  // And one in cloud storage: the copy is the object, fetched up to `[storage] preview_mb`.
  const inside = $derived((!!pane?.archive || !!pane?.history || !!pane?.storage) && !!raw && !raw.is_dir && raw.name !== "..");
  const inHistory = $derived(!!pane?.history && inside);
  /** Only a copy shows these: nothing is read from memory or as it is unpacked. */
  const copyOnly = $derived(inHistory || (!!pane?.storage && inside));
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
    inside && !copyOnly && !moduleOff("chess") && (/\.(pgn|pgn\.gz|pgn\.zst|pdn|pbn|kif|kifu|csa|epd|fen)$/i.test(raw.name) || (/\.sgf$/i.test(raw.name) && raw.size <= MAX_WHOLE)) && !copied.includes(raw.path),
  );
  /** What the kind's viewer needs (`viewers::reads`): a stream or the whole file, read from
   *  memory as the archive unpacks it, or else a copy. */
  const reads = (f) => viewerReads(previewKind(f));
  // A `.bin` (maybe an opening book, told by `chess_is_book` below) is read from memory up to 64 MB.
  /** Rendered documents are previewed by a session (`preview::document`), which reads a file on
   *  the disk: one inside an archive gets its copy. */
  const DOCUMENTS = ["markdown", "mermaid", "graphviz", "asciidoc", "html", "docx", "notebook"];
  /** The documents with a Source switch (in the header): their source is drawn here. */
  const SOURCED = ["markdown", "mermaid", "graphviz", "asciidoc", "html"];
  const sourced = (k) => SOURCED.includes(k) && ui.previewSource === true;
  const direct = $derived(inside && !copyOnly && !(DOCUMENTS.includes(previewKind(raw)) && !sourced(previewKind(raw))) && (reads(raw) === "stream" || (reads(raw) === "whole" && raw.size <= MAX_WHOLE)) && !(/\.bin$/i.test(raw.name) && raw.size > MAX_WHOLE) && !copied.includes(raw.path));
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
   *  (`preview_open`): `blocks` or `web`, drawn by `Blocks`; `here` when it had none for the
   *  file (one inside an archive, read from memory, or one that cannot be read), which is drawn
   *  below by its kind. Until core answers, none. */
  let opened = $state({ path: "", kind: "", arm: "" });
  /** The plugin web frame: its box, and whether the pointer is over it. A message from its own script counts as input only while the user is in it (focus or pointer), else as `heard` (#1426). */
  let frameBox = $state(null);
  let overFrame = $state(false);
  /** The frame took the focus by a user act (`frameFocus`): a script that calls `focus()` itself does not count. */
  let userFocus = false;
  let tabAt = 0;
  /** When the user last did something in the frame, as far as the app can tell: entered it with the
   *  pointer or by Tab, or clicked or typed there; and when last in the app around it, the
   *  press or the key that opened this preview included. */
  let actedAt = 0;
  let aroundAt = Date.now();
  /** When the pointer last moved in the app: the frame is entered only on the pointer's way in (`entered`). */
  let movedAt = -Infinity;
  /** A click or a key in the frame is seen here only as the page having been used (`usedInside`). */
  const acted = () => usedInside(!!navigator.userActivation?.isActive, Date.now() - aroundAt);
  const focusInside = () => !!frameBox?.contains(document.activeElement);
  /** Whether the user is in the plugin frame now (`userIn`): the pointer over it, or the focus given to it by a user act, and something done there lately. */
  const inFrame = () => {
    if (acted()) {
      actedAt = Date.now();
      userFocus = focusInside();
    }
    return userIn(overFrame, userFocus && focusInside(), document.hasFocus(), Date.now() - actedAt);
  };
  $effect(() => {
    const around = () => (aroundAt = Date.now());
    const key = (ev) => (around(), ev.key === "Tab" && (tabAt = Date.now()));
    const blur = () => (userFocus = frameFocus(focusInside(), Date.now() - tabAt, acted())) && (actedAt = Date.now());
    const focus = () => focusInside() || (userFocus = false);
    window.addEventListener("keydown", key, true);
    const acts = ["pointerdown", "pointerup", "keyup"];
    for (const name of acts) window.addEventListener(name, around, true);
    const moved = () => (movedAt = Date.now());
    window.addEventListener("pointermove", moved, true);
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    return () => (acts.forEach((name) => window.removeEventListener(name, around, true)), window.removeEventListener("keydown", key, true), window.removeEventListener("pointermove", moved, true), window.removeEventListener("blur", blur), window.removeEventListener("focus", focus));
  });
  // A new session: no pointer or focus carried over from the last frame.
  $effect(() => {
    opened?.id;
    overFrame = false;
    userFocus = false;
    actedAt = 0;
    aroundAt = Date.now();
  });
  let bodyW = $state(0);
  let bodyH = $state(0);
  /** The file the door is asked about: by its path, so a refresh that hands over a new entry
   *  for the same file keeps its session. */
  const doorPath = $derived(e && (!e.is_dir || kindAny === "netron") ? e.path : "");
  /** A Find hit's game, taken from `ui.chessAt` until its session is asked for: not reactive, so
   *  the run of the effect that clearing `ui.chessAt` starts still opens at it. */
  let pendingAt = null;
  $effect(() => {
    const path = doorPath;
    const k = kindAny;
    // A preview tool's choice changed (Preview with…, Settings): the session is opened anew.
    const tools = ui.toolsChanged;
    // The session of the file shown before closed with its blocks: never draw it again.
    if (untrack(() => opened.path) !== path || untrack(() => opened.kind) !== k || untrack(() => opened.tools) !== tools) opened = { path: "", kind: "", arm: "" };
    // Diff and blame are drawn here, from the file: no session while they show (its blocks
    // closed it), and a new one after.
    if (diffing || blaming) return void (opened = { path: "", kind: "", arm: "" });
    // Coxswain's own index or store: what it holds is drawn here, no session.
    if (own) return void (opened = { path: "", kind: "", arm: "" });
    if (!path || ["output", "online", "locked", "in-archive"].includes(k)) return;
    // A GPX file's, a calendar's, an address book's, a data file's, a BOM's, provenance's or a
    // document's Source is drawn here, from the file: no session while it shows.
    if ((["gpx", "calendar", "contacts", "data", "bom", "provenance"].includes(k) || SOURCED.includes(k)) && source) return void (opened = { path: "", kind: "", arm: "" });
    // A data file inside a locked archive: opened again once its password is given.
    tries;
    const size = untrack(() => ({ width: Math.round(bodyW), height: Math.round(bodyH) }));
    // The other pane's folder: provenance looks for the files it names there too, and checks
    // again when it changes.
    const beside = k === "provenance" && ui.dual ? (otherTab()?.dir ?? null) : null;
    // The cursor running over files opens nothing: only where it stops (150 ms), as a plugin's
    // preview waits.
    // A Find hit's game: the session opens at it (`ui.chessAt`), once; also when the hit comes
    // after the file is shown.
    if (ui.chessAt?.path === path) {
      pendingAt = ui.chessAt;
      ui.chessAt = null;
    } else if (pendingAt && pendingAt.path !== path) pendingAt = null;
    const at = pendingAt?.path === path ? pendingAt : null;
    const state = at ? (at.hit != null ? `hit:${at.hit}` : `${at.index} 0`) : null;
    // A later run of this effect (Diff, Source, another file) makes this answer stale.
    let stale = false;
    const wait = setTimeout(() => {
      return invoke("preview_open", { path, kind: k, ...size, state, beside }).then(
      // A session opened for a file or kind no longer shown, or after the pane closed, is closed
      // at once; the blocks close theirs.
      async (o) => {
        if (stale || paneGone || e?.path !== path || kindAny !== k || ui.toolsChanged !== tools) return void (o.id && invoke("preview_close", { id: o.id }));
        // Opened at the Find hit's game: done with it.
        if (at && pendingAt === at) pendingAt = null;
        // Follow log (the action): the text preview follows the file from the start.
        if (o.id && ui.followLog === path) {
          ui.followLog = "";
          const r = await invoke("preview_event", { id: o.id, event: { press: ["follow", null] } }).catch(() => null);
          if (r?.view) o = { ...o, view: r.view };
        }
        opened = { path, kind: k, tools, ...o };
      },
      // No session: drawn here, now that the door has answered. Games in an archive
      // that wants a password: asked for as for any file in it; games that cannot be read as
      // they unpack (ChessBase, SCID): read from a copy.
      (err) => {
        if (stale || paneGone || e?.path !== path || kindAny !== k) return;
        // A plugin that could not open says why where its preview would be.
        if ((k === "chess" || k === "go") && String(err).includes(LOCKED)) return void (lockedAt = untrack(() => raw.path));
        if ((k === "chess" || k === "go") && untrack(() => inside)) return void needsCopy(untrack(() => raw.path));
        opened = k === "plugin" ? { path, kind: k, arm: "here", error: String(err?.message ?? err) } : { path, kind: k, arm: "here" };
      },
    );
    }, 150);
    return () => {
      stale = true;
      clearTimeout(wait);
    };
  });
  /** A command's output, as a text preview (`preview_output`). */
  let outputOpened = $state(null);
  $effect(() => {
    const text = output?.text;
    if (!text) return void (outputOpened = null);
    invoke("preview_output", { text, width: Math.round(untrack(() => bodyW)), height: Math.round(untrack(() => bodyH)) }).then(
      (o) => (!paneGone && output?.text === text ? (outputOpened = { ...o, text }) : invoke("preview_close", { id: o.id })),
      () => {},
    );
  });
  let paneGone = false;
  onDestroy(() => (paneGone = true));
  const arm = $derived(opened.path === e?.path && opened.kind === kindAny ? opened.arm : "");
  /** Whether the file shown has a session, drawn by `Blocks`. */
  const session = $derived(arm === "blocks" || arm === "web");
  /** Whether `f`, a picture, font, tracker module or GPX file (`preview::media`), is drawn here,
   *  not in blocks: inside an archive, or once the door has said it is no session's. Read only
   *  then, so a file on the blocks is not read twice. */
  const drawnHere = (f) => inside || (opened.path === f?.path && opened.arm === "here");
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
  /** Kinds whose text is read here; the rest are drawn by a renderer or by the Rust side. */
  const TEXTUAL = ["text", "markdown", "mermaid", "data", "jsonl", "calendar", "contacts", "log", "graphviz", "asciidoc", "html", "bom", "provenance"];

  // Load text-like previews; debounced so holding an arrow key stays smooth.
  $effect(() => {
    const cur = e;
    const k = kind;
    text = "";
    html = "";
    const src = source;
    const diff = diffing;
    if (!cur || cur.is_dir || !(TEXTUAL.includes(k) || diff)) return;
    // The BOM and provenance previews read the file themselves (in blocks); only the source, or
    // the text of one they could not read, is read here.
    const blockSource = (k === "bom" || k === "provenance") && src;
    // A text, a log or JSON Lines on the blocks (`preview::text`) reads itself; its diff is read
    // here. Until the door has answered for it, nothing is read (it may need nothing).
    if (!diff && !blockSource && (session || (["text", "log", "jsonl"].includes(k) && opened.path !== cur.path))) return;
    // A calendar, an address book and a data file are drawn by their session (`preview::structured`):
    // their text only for Source, or read from memory inside an archive (a locked one asks here).
    if (["calendar", "contacts", "data"].includes(k) && !src && !diff && !direct) return;
    // A rendered document is its session's (`preview::document`): only its source is read here.
    if (DOCUMENTS.includes(k) && !(SOURCED.includes(k) && src) && !diff) return;
    const timer = setTimeout(async () => {
      try {
        if (diff) {
          // In a history the diff is git's, of the file there, not of the copy shown.
          const d = await invoke("git_diff", { path: inHistory ? raw.path : cur.path });
          const h = d ? await highlightOff(d, "diff") : highlight(t("preview.no_changes"), "plaintext");
          if (e?.path === cur.path) h == null ? (text = d) : (html = h);
          return;
        }
        // A Polyglot opening book: its moves on a board (the games preview), unless the source is asked for.
        if (k === "text" && !src && !moduleOff("chess") && /\.bin$/i.test(cur.name) && (await invoke("chess_is_book", { path: cur.path }))) {
          if (e?.path !== cur.path) return;
          ui.book = cur.path;
          sniffed = { path: cur.path, kind: "chess" };
          return;
        }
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
        if (e?.path !== cur.path) return;
        if (!bin && s.length < 200_000) {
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

  // Documents, notebooks and fonts, each rendered by a library loaded on first use.
  let rich = $state(null);
  $effect(() => {
    const cur = e;
    const k = kind;
    const was = untrack(() => rich);
    if (was?.face) document.fonts.delete(was.face);
    rich = null;
    // Inside an archive: from memory (`?inside`), else from a copy after all.
    const unpacked = direct;
    const read = (render) => render(cur.path, unpacked && insideQuery()).catch((err) => {
      if (unpacked) failed(cur.path);
      throw err;
    });
    if (!["font", "drawio"].includes(k)) return;
    if (k === "font" && !drawnHere(cur)) return;
    const timer = setTimeout(async () => {
      let r;
      try {
        if (k === "font") r = await read(loadFont);
        else if (k === "drawio") {
          // The file, or the diagram inside a .drawio.svg or .drawio.png (export::drawio_xml).
          const xml = await invoke("drawio_xml", { path: cur.path });
          r = xml ? { drawio: xml, pages: drawioPages(xml) } : { error: t("preview.drawio_none") };
          // A new diagram starts unshown, on its first page, until its frame says otherwise.
          (drawioShown = false), (drawioError = ""), (drawioPage = 0);
        }
      } catch (err) {
        r = { error: String(err?.message ?? err) };
      }
      if (e?.path !== cur.path) {
        if (r.face) document.fonts.delete(r.face);
        return;
      }
      rich = r;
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
    if (kind !== "picture" || !drawnHere(cur)) return;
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


  // Tracker music: its instruments' and samples' names (its facts come with the others). A
  // .mod that is Modula-2 source is shown as text.
  let tracker = $state(null);
  $effect(() => {
    const cur = e;
    tracker = null;
    if (kind !== "tracker" || !drawnHere(cur)) return;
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
  /** The file `own` is about: kept while a refresh hands over a new entry for the same file. */
  let ownPath = "";
  $effect(() => {
    const cur = e;
    if (cur?.path === ownPath && !diffing) return;
    own = null;
    ownPath = "";
    ownSaid = "";
    ownClearing = false;
    if (!cur || cur.is_dir || inside || diffing || !/\.(bin|db|sqlite3?|db3)$/i.test(cur.name)) return;
    const timer = setTimeout(async () => {
      const r = await invoke("own_store", { path: cur.path }).catch(() => null);
      if (e?.path === cur.path) [own, ownPath] = [r, r ? cur.path : ""];
    }, 80);
    return () => clearTimeout(timer);
  });
  async function clearOwn() {
    if (!ownClearing) return (ownClearing = true);
    ownClearing = false;
    ownSaid = await invoke("disk_clear", { id: own.item, models: false, outside: false }).catch((err) => String(err));
  }

  // Facts under any file: photo EXIF, audio tags, what an executable is built for.
  let facts = $state([]);
  $effect(() => {
    const cur = e;
    facts = [];
    // A local model's facts are its session's first tab: not read twice.
    if (!cur || (cur.is_dir && kind !== "netron") || online || (kind === "model" && session)) return;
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
    if (kind !== "gpx" || !cur || !drawnHere(cur)) return;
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
    if (!cur || cur.is_dir || online || !isSpeech(cur.name) || inside) return;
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

  $effect(() => {
    if (kind !== "disk_image" || !e || opened.path !== e.path || opened.kind !== kindAny) return;
    // Not read as a disk image (its session is the text one): shown as text, as before.
    if (opened.arm === "here" || opened.text) sniffed = { path: e.path, kind: "text" };
    else if (opened.arm) diskSeen.add(e.path);
  });
  // A `.drawio.png` or `.drawio.svg` with no diagram in it (its session is the text one): the picture it is.
  $effect(() => {
    if (kind === "drawio" && e && opened.path === e.path && opened.text && /\.(png|svg)$/i.test(e.name)) sniffed = { path: e.path, kind: "image" };
  });

  // Folder: summary and notes.
  $effect(() => {
    const cur = e;
    summary = null;
    // In cloud storage the path is a virtual one: nothing on disk to count.
    if (kind !== "folder" || !cur || cur.name === ".." || pane.storage) return;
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
    // Cloud storage has no notes: its folders are not on this disk.
    if (!dir || pane.storage) return;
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

<!-- Page n of count, with the buttons before and after: a TIFF's pages, a comic's. -->
{#snippet pager(n, count, go)}
  <div class="pager" role="group" aria-label={t("facts.pages")}>
    <button class="render" disabled={n <= 0} title={t("preview.previous_page")} aria-label={t("preview.previous_page")} onclick={() => go(n - 1)}>‹</button>
    <span>{t("preview.page_of", { n: num(n + 1), count: num(count) })}</span>
    <button class="render" disabled={n >= count - 1} title={t("preview.next_page")} aria-label={t("preview.next_page")} onclick={() => go(n + 1)}>›</button>
  </div>
{/snippet}

<!-- Under a file in either arm: ffmpeg's, ImageMagick's, GDAL's, OpenSCAD's and KiCad's work on
     it, and a recording's transcript. -->
{#snippet workOnIt()}
      {#if !e.is_dir && !inside && !pane.snapshot && !pane.package && (isMedia(e.name) || isEditable(e.name) || isScad(e.name) || isKicad(e.name) || kind === "geo" || kind === "gpx" || geoSource || geoTiff)}
        <!-- ffmpeg's, ImageMagick's, GDAL's and OpenSCAD's work on it: offered under every video, song, photo, geodata and model. -->
        {@const program = isKicad(e.name) ? 4 : isScad(e.name) ? 3 : kind === "geo" || kind === "gpx" || geoSource || geoTiff ? 2 : isEditable(e.name) ? 1 : 0}
        {@const act = ["convert_media", "edit_pictures", "convert_geodata", "export_model", "export_kicad"][program]}
        <p class="more"><button class="render" onclick={() => convertMedia(program, [e.path])}>{t(`action.${act}`)}</button>{#if ui.cfg.actions[act]?.[1]} <kbd>{ui.cfg.actions[act][1]}</kbd>{/if}</p>
      {/if}
      {#if e && !e.is_dir && isSpeech(e.name) && !inside}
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
{/snippet}

<!-- A session's sealed web view: the documents' viewer (#1357), or draw.io's, which is sent the
     diagram here (`drawio_xml`). -->
{#snippet web(b, ctx)}
  {#if kind === "drawio"}
    {#if rich?.error}<p class="more">{rich.error}</p>{:else if rich?.drawio !== undefined}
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
          {#key rich.drawio}<SealedFrame trusted viewer="drawio" title={e.name} onmessage={(m, reply) => drawioMessage(m, reply, rich.drawio)} failed={(err) => (drawioError = err)} />{/key}
        </div>
    {/if}
  {:else}
    <DocsFrame id={opened.id} block={b} {ctx} title={e?.name ?? ""} />
  {/if}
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
    {#if !output.text}
      <p class="body empty">{t("preview.no_output")}</p>
    {:else if outputOpened?.text === output.text}
      <div class="body logs">{#key outputOpened.id}<Blocks opened={outputOpened} />{/key}</div>
    {/if}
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
          · <span class="age" class:chip={chip(e.modified)} style={chip(e.modified)}>{age(e.modified)}</span>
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
          <button class:on={!source} onclick={() => (ui.previewSource = false)}>{t("preview.tree")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
        {#if session}<button class="icon-btn" title={t("bom.window")} onclick={() => (ui.modal = { kind: "blocks", path: e.path, file: kindAny })}>{"\u{f065}"}</button>{/if}
      {:else if !diffing && kind === "provenance"}
        <div class="modes" role="group" aria-label={t("preview.show")}>
          <button class:on={!source} onclick={() => (ui.previewSource = false)}>{t("provenance.flow")}</button>
          <button class:on={source} onclick={() => (ui.previewSource = true)}>{t("preview.source")}</button>
        </div>
        {#if session}<button class="icon-btn" title={t("provenance.window")} onclick={() => (ui.modal = { kind: "blocks", path: e.path, file: kindAny })}>{"\u{f065}"}</button>{/if}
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
      <!-- A games file in a window of its own, as Open games (Alt+K) opens it. -->
      {#if arm === "blocks" && (kind === "chess" || kind === "go")}<button class="icon-btn" title={t("chess.window")} onclick={() => (ui.modal = { kind: "blocks", path: e.path, any: kind, feature: kind })}>{"\u{f065}"}</button>{/if}
      {@render closer()}
    </header>

    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="body" class:flush={(kind === "bom" || kind === "chess" || kind === "go" || kind === "provenance") && !source && !diffing} class:logs={session && !own && !diffing && !blaming && !(source && (kind === "bom" || kind === "provenance"))} onclick={linkClick} bind:clientWidth={bodyW} bind:clientHeight={bodyH}>
      <!-- Coxswain's own index or store: what it holds, not its bytes. -->
      {#if session && !own && !diffing && !blaming && !(source && (kind === "bom" || kind === "provenance"))}
        <!-- Make PDF searchable: offered on every PDF, said why on one without text (a scan). -->
        {#if kind === "pdf"}<p class="more">{#if scanned === e.path}{t("preview.scanned")} {/if}<button class="render" onclick={() => makeSearchable([e.path])}>{t("action.searchable_pdf")}</button> <kbd>{ui.cfg.actions.searchable_pdf?.[1] ?? ""}</kbd></p>{/if}
        <!-- A plugin's own web page, from its package's web/ folder, sealed; its messages go to its session. -->
        {#snippet pluginWeb()}{#if opened.web?.url}<div class="inframe" bind:this={frameBox} onpointerover={(ev) => ((overFrame = true), entered(Date.now() - movedAt, ev.pointerType) && (actedAt = Date.now()))} onpointerout={(ev) => frameBox?.contains(ev.relatedTarget) || (overFrame = false)}><SealedFrame opened={opened.web} title={e.name} onmessage={(d, reply) => typeof d.message === "string" && invoke("preview_event", { id: opened.id, event: { [inFrame() ? "message" : "heard"]: d.message } }).then((r) => r?.next === "reply" && reply({ reply: r.text }), () => {})} /></div>{:else if opened.web?.error}<p class="more">{opened.web.error}</p>{/if}{/snippet}
        <!-- Nothing plays a tracker module here: its program does, as Enter opens it. -->
        {#if kind === "tracker" && !opened.text}<p class="more">{t("preview.tracker", { key: ui.cfg.actions.open?.[1] ?? "Enter" })}</p>{/if}
        <!-- A model's graph (`preview::Models`, its web view): its facts first, then Netron. -->
        {#if arm === "web" && kind === "netron" && facts.length}<dl class="facts">{#each facts as [k, v] (k)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>{/if}
        {#snippet netron()}{#if NetronView && opened.web}<NetronView opened={opened.web} name={e.name} dir={e.is_dir} />{/if}{/snippet}
        {#key opened.id}<Blocks {opened} onlocked={() => (lockedAt = raw.path)} title={e.name} web={opened.plugin ? pluginWeb : kind === "netron" ? netron : web} />{/key}
        {@render workOnIt()}
        <!-- The sessions leave a file's facts (EXIF, tags, an image's config) to the app here. -->
        {#if facts.length && kind !== "netron"}<dl class="facts extra">{#each facts as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>{/if}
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
        {:else if pane.storage}
          <p class="more">{t("storage.preview_opening")}</p>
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
      {:else if kind === "bom" || kind === "provenance"}
        {#if html}<pre class="mono code"><code class="hljs">{@html html}</code></pre>{:else}<pre class="mono">{text}</pre>{/if}
        {#if truncated}<p class="more">{t("preview.showing_first", { size: size(LIMIT) })}</p>{/if}
      {:else if kind === "image"}
        <div class="media checker"><img src={src(e.path)} alt={e.name} onerror={() => direct && failed(e.path)} /></div>
      {:else if kind === "picture"}
        {#if pic?.error}
          <p class="more">{pic.error}</p>
        {:else if pic}
          {#if pic.pages > 1}{@render pager(picPage, pic.pages, (p) => (picAt = { path: e.path, page: p }))}{/if}
          <div class="media checker"><img src={convertFileSrc(pic.file)} alt={e.name} /></div>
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
          <video src={src(e.path)} controls preload="metadata" onerror={() => (direct ? failed(e.path, undefined, true) : (sniffed = { path: e.path, kind: "video_other" }))}></video>
        </div>
      {:else if kind === "audio"}
        <div class="media"><audio src={src(e.path)} controls preload="metadata" onerror={() => (direct ? failed(e.path, undefined, true) : (sniffed = { path: e.path, kind: "audio_other" }))}></audio></div>
      {:else if kind === "pdf"}
        <!-- A PDF on disk is the PDF session's (`preview::Pdf`); one read from inside an archive,
             which a session cannot open yet, is shown here. -->
        <iframe class="pdf" src={src(e.path) + "#zoom=page-width"} title={e.name}></iframe>
      <!-- A document's, a data file's, a calendar's or an address book's Source, drawn here. -->
      {:else if (DOCUMENTS.includes(kind) || ["data", "calendar", "contacts"].includes(kind)) && (html || text)}
        {#if html}<pre class="mono code"><code class="hljs">{@html html}</code></pre>{:else}<pre class="mono">{text}</pre>{/if}
      {:else if rich?.error}
        <p class="more">{rich.error}</p>
      {:else if rich?.family}
        <div class="font" style:font-family="'{rich.family}'">
          <p style:font-size="2.6em">{t("preview.font_sample1")}</p>
          <p style:font-size="1.6em">{t("preview.font_sample2")}</p>
          <p style:font-size="1.1em">ABCDEFGHIJKLMNOPQRSTUVWXYZ<br />abcdefghijklmnopqrstuvwxyz<br />0123456789 &amp;@#$%*(){"{}"}[]&lt;&gt;?!</p>
          <p style:font-size="0.85em">{t("preview.font_sample3")}</p>
        </div>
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
          <!-- In cloud storage nothing is measured: each folder would be requests to the store. -->
          {#if !pane.storage}
          <dt>{t("preview.total_size")}</dt>
          <dd>
            {#if pane.sizes[e.path] !== undefined}{size(pane.sizes[e.path])}{:else}<button class="link" onclick={calcSize}>{t("preview.calculate")}</button>{/if}
            <!-- Where those bytes go: Space, the treemap. -->
            {#if !pane.archive && !pane.history && !pane.snapshot && !pane.package}· <button class="link" title={t("space.preview_tip")} onclick={() => openSpace(tab(), e.path)}>{"\u{f200}"} {t("space.open")}</button> <kbd>{ui.cfg.actions.space_view?.[1] ?? ""}</kbd>{/if}
          </dd>
          {/if}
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
      {@render workOnIt()}
      {#if facts.length && kind !== "netron" && !(kind === "text" && !html && binary)}
        <dl class="facts extra">
          {#each facts as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}
        </dl>
      {/if}
      {/if}
    </div>

    <!-- Notes belong to folders on disk: none inside an archive, a history or cloud storage. -->
    {#if !pane.archive && !pane.history && !pane.storage}
    <section class="notes">
      <label for="notes">{"\u{f249}"} {notesDir === pane.dir ? t("preview.notes_here") : t("preview.notes_for", { name: e.name })}</label>
      <textarea id="notes" dir="auto" bind:this={noteArea} bind:value={note} onblur={saveNote} placeholder={t("preview.notes_placeholder")}></textarea>
    </section>
    {/if}
  {/if}
</aside>

<style>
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
    font-size: 0.9em;
  }
  .age.chip {
    border-radius: var(--r-sm);
    padding: 0 5px;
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
  /* A preview in blocks scrolls its own rows: the body holds it to the pane's height. */
  .body.logs {
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  /* Under blocks: a long list scrolls on its own, the blocks keep the rest. */
  .body.logs > .facts.extra {
    flex: 0 0 auto;
    max-height: 50%;
    overflow: auto;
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
  .font p {
    margin: 0 0 14px;
    line-height: 1.25;
    overflow-wrap: anywhere;
  }
  .book {
    margin: 0 0 8px;
    font-size: 1.1em;
  }
  /* A fact with several lines has several dd: each goes under the first, in the value column;
     placed by themselves they fell into the name column and pushed the values out of sight (#1679). */
  .facts dd {
    grid-column: 2;
    min-width: 0;
    overflow-wrap: anywhere;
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
  .inframe { display: contents; }
  .more {
    color: var(--hidden-fg);
    font-size: 0.85em;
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
  .icon-btn {
    font-family: var(--icon-font);
    padding: 2px 6px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
  }
</style>
