<script>
  // One block of a preview's view (Blocks.svelte): drawn by its type, its large parts fetched
  // only where they are on screen (Rows.svelte draws only those), its keys from coxswain-core.
  // Containers draw their children with this component again. Every text is drawn as text.
  import { tick, untrack, onDestroy } from "svelte";
  import Rows from "./Rows.svelte";
  import Block from "./Block.svelte";
  import Media from "./Media.svelte";
  import { t } from "./i18n.svelte.js";
  import { keyString, keyShown, invoke, convertFileSrc } from "./lib.js";
  import { ui } from "./app.svelte.js";
  import { loadFont, highlightChunk } from "./renderers.js";
  import { CHUNK, WRAP_MOST, textWidth, chunksFor, keyAct, around, nextHit, tintClass, nextSort, symbol, goLine, boardOf, cardWords, markClasses, countText, treeList, rowOf, hexLines, unbase64, isWeb, shownLink, lineLink, htmlLines, PICKABLE, rowList, childKeys, userRange, keepNear, dropTiles, chosenTabs, widen, columnFlex, wheelColumns, nearRows, keepNearRows, promptSelection } from "./blocks.js";
  import { innerHeight } from "svelte/reactivity/window";

  /** `depth`: how deep in containers and pages; past `MAX_DEPTH` nothing more is drawn. */
  let { view, index, ctx, depth = 0 } = $props();
  const MAX_DEPTH = 16;

  const b = $derived(depth > MAX_DEPTH ? null : view.blocks[index]);
  const ROW = 20;
  /** Parts a column gives the height they need. */
  const SHORT = ["buttons", "choice", "note"];
  const ownHeight = (c, i) => b.shares[i] === 0 || (!b.across && SHORT.includes(view.blocks[c]?.type));
  /** Bumped when a fetch lands: what is drawn from the store is drawn again. */
  let version = $state(0);
  /** What was fetched for this block at this revision (Blocks.svelte keeps it while it lasts). */
  const st = $derived(b ? ctx.store(b.id, b.revision) : null);
  let cursor = $state(0);
  let cell = $state([0, 0]);
  /** The part of a picture the keys are on. */
  let region = $state(0);
  let tab = $state(-1);
  let el = $state();
  let width = $state(0);
  let height = $state(0);

  // The thing the view focuses, when it is in this block.
  let focusWas = "";
  $effect(() => {
    const f = view.focus;
    // The same focus in the next view (a tick) leaves the cursor where the user put it.
    const now = JSON.stringify(f ?? null);
    if (now === focusWas) return;
    focusWas = now;
    if (f?.block !== index || !f.target) return;
    if (f.target.cell) cell = f.target.cell;
    if (f.target.row !== undefined) cursor = f.target.row;
    // The view moved the cursor, not the user: the session is not told of it, and the user's
    // next move is told even to a row told before.
    moved = false;
    pointed = "";
  });
  // A tab the user chose stays until the view shows another one, or a new revision of the tabs
  // shows one past the first (a session bringing a tab forward: an SQL answer, #1563).
  let lastShown;
  $effect(() => {
    const now = b?.type === "tabs" && b.shown ? `${b.shown}:${b.revision}` : b?.shown;
    if (now !== lastShown) {
      lastShown = now;
      tab = -1;
    }
  });

  const tkey = (tg) => JSON.stringify(tg);
  const marked = (tg) => (version, markClasses(st?.marks.get(tkey(tg)) ?? 0));

  /** A fetched answer into the store it was asked for: marks, then the items from `from`. */
  function land(s, r, from, items) {
    if (!r) return;
    for (const [tg, m] of r.marks ?? []) s.marks.set(tkey(tg), m);
    items(r).forEach((x, i) => s.items.set(from + i, x));
    // A text's longest line so far, in characters: the lines keep that width, so a place
    // scrolled sideways holds as shorter lines come into view (#1571).
    if (b.type === "text") for (const l of items(r)) s.longest = Math.max(s.longest ?? 0, Array.isArray(l) ? textWidth(l.map((x) => x.t).join("")) : 0);
    version++;
  }

  /** The range drawn last: only a scroll to another range is the user's; the first draw and a
   *  count that grew are redraws (`redraw`: they keep no session alive). */
  let drawn = "";
  const fresh = (first, last) => {
    const now = `${first}:${last}`;
    const redraw = !userRange(drawn, now);
    drawn = now;
    return redraw;
  };

  /** The rows drawn last (`first`, `last`), and whether this Block is gone: a chunk fetched or
   *  coloured only while it is near them and the Block is there (#1823). */
  let rowsDrawn = [0, 0];
  let dead = false;
  onDestroy(() => (dead = true));
  const wanted = (s, a, z) => !dead && !s.dropped && s.asked.get(a) === z && nearRows(a, z, rowsDrawn[0], rowsDrawn[1]);
  /** Rows `first..last` drawn: chunks far from them dropped, those near them fetched. */
  function near(s, first, last) {
    rowsDrawn = [first, last];
    keepNearRows(s, first, last, cursor);
  }
  /** Whether a fetch of chunk `a..z` came back to be landed: not one dropped meanwhile, nor one
   *  the queue let go (`false`), which is asked again when it is near. */
  function landing(s, a, z, r) {
    if (r === false && s.asked.get(a) === z) s.asked.delete(a);
    return r !== false && s.asked.get(a) === z;
  }

  function fetchRange(first, last) {
    const s = st;
    const redraw = fresh(first, last);
    near(s, first, last);
    for (const [a, z] of chunksFor(first, last, b.count?.n ?? 0, s.asked)) {
      s.asked.set(a, z);
      const table = b.type === "table";
      ctx.fetch(b.id, b.revision, table ? { rows: [a, z] } : { lines: [a, z] }, redraw, () => wanted(s, a, z)).then((r) => {
        if (!landing(s, a, z, r)) return;
        // A line's own number (a file's line under a filter), when the session gives them.
        if (!table && r?.numbers?.length) {
          s.numbers ??= new Map();
          r.numbers.forEach((n, j) => s.numbers.set(a + j, n));
          s.widest = Math.max(s.widest ?? 0, ...r.numbers);
        }
        if (table && r?.rows) s.widths = widen(s.widths, b.columns, r.rows);
        land(s, r, a, (r) => (table ? r.rows : r.lines) ?? []);
        if (!table && b.language && b.language !== "prose" && r?.lines) colour(s, a, z, r.lines, b.language);
      });
    }
  }

  /** L: a text's line numbers off, as the terminal app's L turns them (#1576). */
  let numbersOff = $state(false);
  /** G: the line to go to, being typed; null while not asked. */
  let goingTo = $state(null);
  /** Enter on the line typed after G: the cursor goes to that line, kept within the text (a
   *  text the session wraps, with no cursor, scrolls to it). A line past those read so far, while
   *  the text is still read, is not found yet; text that is no number is not found. */
  function goKey(ev) {
    if (ev.key !== "Enter" && ev.key !== "Escape") return;
    ev.preventDefault();
    ev.stopPropagation();
    const typed = goingTo.trim();
    goingTo = null;
    el.focus();
    if (ev.key !== "Enter") return;
    const i = goLine(typed, b.count);
    if (i === "no") return ctx.say(t("viewer.not_found", { text: typed }));
    if (i === "later") return ctx.say(t("viewer.still_reading"));
    if (i === null) return;
    moved = true;
    if (wrapped && !ownWrap) tick().then(() => wrapEl?.children[i]?.scrollIntoView({ block: "start" }));
    else cursor = i;
  }
  /** The numbers' width: the widest number the block has shown, so the header and every line
   *  start at the same place. */
  const noW = $derived(numbersOff ? "0ch" : (version, `${Math.max(4, String(Math.max(b?.count?.n ?? 0, st?.widest ?? 0)).length)}ch`));
  /** A table's column widths in characters (`widen`): by their names until rows come. */
  const colW = $derived(b?.type === "table" ? (version, widen(st?.widths, b.columns, [])) : null);
  /** A table column's flex: its width, the last one taking what is left of the pane. */
  const colFlex = (j) => (colW ? columnFlex(colW, j) : null);
  /** The first column a table shows: ← → and the wheel sideways move it a column at a time, as
   *  the terminal app does (#1561). Not a scroll of one wide row: WebKitGTK left cells unpainted
   *  thousands of pixels in. */
  let firstCol = $state(0);
  const left = $derived(b?.type === "table" ? Math.max(0, Math.min(firstCol, b.columns.length - 1)) : 0);
  const shownCols = $derived(b?.type === "table" ? b.columns.slice(left) : (b?.columns ?? []));
  const sideways = (by) => (firstCol = Math.max(0, Math.min(b.columns.length - 1, left + by)));
  // Another table, or this one sorted or filtered (a new revision), starts at its first column,
  // as in the terminal app, whose place is kept by block and revision.
  let colKey = "";
  $effect(() => {
    const k = b?.type === "table" ? `${b.id}:${b.revision}` : "";
    if (k === colKey) return;
    colKey = k;
    firstCol = 0;
    wheelCarry = null;
  });
  /** The wheel turned sideways (or with Shift) over a table: columns (`wheelColumns`). */
  let wheelCarry = null;
  function wheelSideways(e) {
    const w = b.type === "table" ? wheelColumns(wheelCarry, e) : null;
    if (!w) return;
    e.preventDefault();
    wheelCarry = w.carry;
    if (w.by) sideways(w.by);
  }
  /** How far the lines are scrolled sideways: the header goes with them. */
  let headLeft = $state(0);
  $effect(() => {
    // A W round trip draws the lines anew: the listener goes to the new list.
    void wrapped;
    const box = b?.header ? el?.querySelector(".lines") : null;
    headLeft = box?.scrollLeft ?? 0;
    if (!box) return;
    const on = () => (headLeft = box.scrollLeft);
    box.addEventListener("scroll", on);
    return () => box.removeEventListener("scroll", on);
  });

  /** A text block's chunk of lines `from..to` in its language, by highlight.js on its worker
   *  (its grammar loaded the first time), never on the page's thread: each chunk on its own, so
   *  a comment opened above the chunk is not known in it. Lines a session gave roles of its own
   *  (a log's levels) keep them. A chunk scrolled away meanwhile is not coloured. */
  async function colour(s, from, to, lines, lang) {
    // A search's hit (`hit`) is no role of the session's: the other lines keep their colours.
    if (lines.some((l) => l.some((x) => (x.r !== "plain" && x.r !== "hit") || x.l !== undefined))) return;
    const html = await highlightChunk(lines.map((l) => l.map((x) => x.t).join("")).join("\n"), lang, () => wanted(s, from, to));
    if (html == null || !wanted(s, from, to)) return;
    htmlLines(html).forEach((h, i) => !lines[i]?.some((x) => x.r === "hit") && s.items.set(from + i, Object.assign([...(s.items.get(from + i) ?? [])], { html: h })));
    version++;
  }

  function fetchBytes(first, last) {
    const s = st;
    const { start, end } = b;
    near(s, first, last);
    for (const [a, z] of chunksFor(first, last, Math.ceil((end - start) / 16), s.asked)) {
      s.asked.set(a, z);
      ctx.fetch(b.id, b.revision, { bytes: [start + a * 16, Math.min(end, start + z * 16)] }, false, () => wanted(s, a, z)).then((r) => landing(s, a, z, r) && r && land(s, r, a, (r) => hexLines(unbase64(r.bytes), r.start)));
    }
  }

  // A tree: the open branches as one list; children fetched by parent and chunk.
  const tree = $derived.by(() => {
    version;
    return b?.type === "tree" ? treeList(b.count.n, st.open, (p) => st.kids.get(p) ?? new Map()) : null;
  });
  function fetchTree(first, last) {
    const s = st;
    const t = tree;
    const redraw = fresh(first, last);
    const a = Math.max(0, first - CHUNK / 2);
    const z = Math.min(t.length, last + CHUNK / 2);
    for (let i = a; i < z; i++) {
      const at = t.at(i);
      if (at.node) continue;
      const c = Math.floor(at.index / CHUNK) * CHUNK;
      const count = at.parent === null ? b.count.n : s.open.get(at.parent);
      const end = Math.min(count, c + CHUNK);
      const key = `${at.parent}:${c}`;
      // Asked already, unless the count grew past what was asked.
      if ((s.asked.get(key) ?? -1) >= end) continue;
      s.asked.set(key, end);
      ctx.fetch(b.id, b.revision, { children: [at.parent, c, end] }, redraw).then((r) => {
        if (!r?.nodes) return;
        for (const [tg, m] of r.marks ?? []) s.marks.set(tkey(tg), m);
        const kids = s.kids.get(at.parent) ?? new Map();
        r.nodes.forEach((n, j) => {
          kids.set(c + j, n);
          // An open node whose children grew shows the new ones.
          if (s.open.has(n.id)) s.open.set(n.id, n.count.n);
        });
        s.kids.set(at.parent, kids);
        version++;
      });
    }
  }
  // The session reveals a node (#1358): when the view's `reveal` changes, this tree opens the
  // nodes it names, fetches the children that lead there, and puts the cursor on its node.
  let revealTo = null;
  /** The most nodes one view opens: more is a wrong view. */
  const MOST_OPENS = 5000;
  $effect(() => {
    const r = view.reveal;
    // Tracked: a store made anew (another revision of the block) gets the reveal too.
    const s = st;
    // Once a reveal for this revision's store: what the user opens and closes stays.
    if (b?.type !== "tree" || !s || s.revealed === r) return;
    s.revealed = r;
    const mine = (view.opens ?? []).filter((o) => o.block === b.id && o.node !== o.parent).slice(0, MOST_OPENS);
    for (const o of mine) {
      if (o.children > 0) s.open.set(o.node, o.children);
      else s.open.delete(o.node);
    }
    const c = view.cursor?.block === b.id ? view.cursor : null;
    revealTo = c;
    // The chunks on the way down to the cursor: without them its row is not known. The rest
    // come as they scroll into view.
    const byNode = new Map(mine.map((o) => [o.node, o]));
    const path = [];
    for (let at = c, n = 0; at && n < 64; at = at.parent === null ? null : byNode.get(at.parent), n++) path.push(at);
    for (const o of path) {
      const from = Math.floor(o.index / CHUNK) * CHUNK;
      const key = `${o.parent}:${from}`;
      const count = o.parent === null ? b.count.n : (s.open.get(o.parent) ?? 0);
      const end = Math.min(count, from + CHUNK);
      if (end <= from || (s.asked.get(key) ?? -1) >= end) continue;
      s.asked.set(key, end);
      ctx.fetch(b.id, b.revision, { children: [o.parent, from, end] }).then((res) => {
        if (!res?.nodes) return;
        for (const [tg, m] of res.marks ?? []) s.marks.set(tkey(tg), m);
        const kids = s.kids.get(o.parent) ?? new Map();
        res.nodes.forEach((n, j) => kids.set(from + j, n));
        s.kids.set(o.parent, kids);
        version++;
      });
    }
    version++;
  });
  // Once the rows down to it are known, the cursor goes to the revealed node.
  $effect(() => {
    const t = tree;
    if (!t || !revealTo) return;
    const row = rowOf(t, revealTo.parent, revealTo.index);
    if (row < 0) return;
    revealTo = null;
    cursor = row;
    pointed = JSON.stringify({ node: t.at(row).node?.id });
  });

  // The cursor rests on a row of a tree, table or text: the session hears it (its details
  // follow; a log keeps the line over a filter, and stops following when it is above the end).
  let pointWait;
  let pointed = "";
  /** The user moved this block's cursor (a key, a click): only then is the session told. */
  let moved = false;
  $effect(() => {
    const i = cursor;
    if (!view.follow || (b?.type !== "tree" && b?.type !== "table" && b?.type !== "text") || !untrack(() => moved)) return;
    clearTimeout(pointWait);
    const tell = (tries) => {
      const target = b.type !== "tree" ? { row: i } : tree?.at(i)?.node ? { node: tree.at(i).node.id } : null;
      // A node not fetched yet: asked again a little later, a few times.
      if (!target) return void (tries > 0 && (pointWait = setTimeout(() => tell(tries - 1), 150)));
      const now = JSON.stringify(target);
      if (now === pointed) return;
      pointed = now;
      ctx.send({ point: [b.id, target] });
    };
    pointWait = setTimeout(() => tell(10), 150);
  });
  onDestroy(() => clearTimeout(pointWait));

  function toggle(node, open) {
    if (!node || !node.count.n) return;
    if (open ?? !st.open.has(node.id)) st.open.set(node.id, node.count.n);
    else st.open.delete(node.id);
    version++;
  }

  /** The rows Rows.svelte draws: one list for the store, whose length and items follow what
   *  lands, so a fetch draws again without Rows taking it for a new list (and scrolling). */
  const lists = new WeakMap();
  /** A split's children by their blocks' ids (`childKeys`). */
  const keys = $derived(b?.type === "split" ? childKeys(view, b.children) : []);
  const rows = $derived.by(() => {
    const s = st;
    if (!s) return { length: 0, slice: () => [] };
    // One list per store, reading the block as it is now: a new view (a tick) is no new list.
    return rowList(lists, s, () => (version, count()), (i) => (tree ? { path: i, ...tree.at(i) } : { path: i, v: s.items.get(i) }));
  });
  /** How many rows the block has now. */
  const count = () => (tree ? tree.length : b?.type === "bytes" ? Math.ceil((b.end - b.start) / 16) : (b?.count?.n ?? 0));

  // A picture or media from a file: its bytes as a blob, shown by the app's own viewers, read
  // once for the store. A picture of tiles: the level that fits the pane, each tile once.
  let tiles = $state.raw([]);
  $effect(() => {
    if (!b) return;
    const src = b.type === "picture" ? b.source : b.type === "media" ? { file: [b.start, b.end], mime: b.mime, path: b.path } : null;
    if (!src) return;
    const s = st;
    if (src.file && src.path) {
      // A whole file on disk: the app's file protocol serves it, by ranges, as to the panels.
      if (s.url) return;
      s.url = `${convertFileSrc(src.path)}${src.mime === "application/pdf" ? "#zoom=page-width" : ""}`;
      version++;
    } else if (src.file) {
      if (s.asked.has("file")) return;
      s.asked.set("file", 1);
      // A song or video plays only from a whole file on disk, which the app's file protocol serves
      // and checks (`movie_refs`), never from bytes a session sends: it is not read.
      if (/^(audio|video)\//.test(src.mime)) return;
      ctx.fetch(b.id, b.revision, { bytes: src.file }, true).then((r) => {
        if (!r || s.dropped) return;
        s.url = URL.createObjectURL(new Blob([unbase64(r.bytes)], { type: src.mime }));
        version++;
      });
    } else if (src.tiles !== undefined) {
      const n = src.tiles;
      const fit = Math.max(1, width || 600);
      const level = n ? Math.min(30, Math.max(0, Math.ceil(Math.log2(b.width / fit)))) : 0;
      const side = Math.max(1, n ?? Math.max(b.width, b.height));
      const cols = Math.min(16, Math.ceil(Math.floor(b.width / 2 ** level) / side));
      const rws = Math.min(16, Math.ceil(Math.floor(b.height / 2 ** level) / side));
      const want = [];
      for (let r = 0; r < rws; r++) for (let c = 0; c < cols; c++) want.push([level, c, r]);
      tiles = want.map(([l, c, r]) => ({ key: `${l}/${c}/${r}`, c, r, side, level: l }));
      // Only the level shown is kept: at most 16 x 16 tiles, each a blob, not a data: URL.
      dropTiles(s, new Set(want.map(([l, c, r]) => `tile ${l}/${c}/${r}`)), (u) => URL.revokeObjectURL(u));
      for (const [l, c, r] of want) {
        const k = `tile ${l}/${c}/${r}`;
        if (s.items.has(k) || s.asked.has(k)) continue;
        s.asked.set(k, 1);
        // Drawn because the view shows it, not asked by the user: a redraw.
        ctx.fetch(b.id, b.revision, { tile: [l, c, r] }, true).then((x) => {
          // A tile dropped meanwhile (another level, another revision) is not kept.
          if (!x?.tile || s.dropped || !s.asked.has(k) || s.items.has(k)) return;
          s.items.set(k, URL.createObjectURL(new Blob([unbase64(x.tile)], { type: "image/png" })));
          version++;
        });
      }
    }
  });

  // A font: its face loaded from its file for the sample, and let go with the block.
  let family = $state("");
  $effect(() => {
    const url = (version, st?.url);
    if (b?.type !== "media" || !b.mime.startsWith("font/") || !b.path || !url) return;
    let face = null;
    let gone = false;
    loadFont(b.path).then(
      (r) => (gone ? document.fonts.delete(r.face) : ((face = r.face), (family = r.family))),
      () => {},
    );
    return () => {
      gone = true;
      if (face) document.fonts.delete(face);
      family = "";
    };
  });

  // A pager's page, fetched as a view of its own (blocks.rs drops a pager inside it).
  const page = $derived.by(() => {
    version;
    if (b?.type !== "pager") return null;
    const s = st;
    const at = b.current;
    const p = s.pages.get(at);
    if (p === undefined) {
      s.pages.set(at, null);
      // The step that brought this page was the user's; the fetch is the view's (a redraw).
      ctx.fetch(b.id, b.revision, { page: at }, true).then((r) => r?.page && s.pages.has(at) && (s.pages.set(at, r.page), version++));
    }
    // Pages far from this one go: a long book kept no more than a few.
    keepNear(s.pages, at);
    return p ?? null;
  });

  // A text that wraps (a game's move text, or one the user wrapped with W): drawn whole, its
  // lines wrapped, fetched at once, with the move shown (its `match` span) kept in view.
  /** W's choice for this block, while this preview is open (null: the session's). */
  let wrapUser = $state(null);
  let wrapKey = "";
  $effect(() => {
    const k = b?.type === "text" ? `${ctx.id}:${b.id}` : "";
    if (k !== wrapKey) (wrapKey = k), (wrapUser = null);
  });
  const wrapped = $derived(b?.type === "text" && (wrapUser ?? b.wrap) && (b.count?.n ?? 0) <= WRAP_MOST);
  /** A text the session wraps (a game's move text) has no cursor; one the user wrapped keeps its
   *  numbers, cursor and parts to pick. */
  const ownWrap = $derived(wrapped && !b.wrap);
  /** W: long lines wrapped or not. Lines in columns (a log's header) and a text too long to draw
   *  whole say why not: ← → read them. */
  function toggleWrap() {
    const on = !wrapped;
    if (on && b.header) return ctx.say(t("preview.wrap_columns"));
    if (on && (b.count?.n ?? 0) > WRAP_MOST) return ctx.say(t("preview.wrap_too_long", { count: WRAP_MOST }));
    wrapUser = on;
  }
  // A wrapped text that grows past what is drawn whole (a followed log) unwraps, and says so.
  $effect(() => {
    if (wrapUser && (b?.count?.n ?? 0) > WRAP_MOST) untrack(() => ((wrapUser = null), ctx.say(t("preview.wrap_too_long", { count: WRAP_MOST }))));
  });
  // The cursor's line stays in view when wrapped: moved, followed or just wrapped.
  $effect(() => {
    if (!ownWrap) return;
    const i = cursor;
    void version;
    tick().then(() => wrapEl?.children[i]?.scrollIntoView({ block: "nearest" }));
  });
  /** ← →: the lines sideways, 8 characters a press, as in the terminal app. */
  function scrollLines(by) {
    const box = el.querySelector(".lines");
    const probe = Object.assign(document.createElement("span"), { style: "position: absolute; width: 8ch" });
    box.append(probe);
    box.scrollLeft += by * probe.getBoundingClientRect().width;
    probe.remove();
  }
  let wrapEl = $state();
  $effect(() => {
    if (!wrapped) return;
    const n = b.count?.n ?? 0;
    if (n) fetchRange(0, n);
  });
  /** A search's hit row still to be shown, its line perhaps not here yet; and the store whose
   *  move shown (or hit) was gone to, so a later chunk does not scroll away from it. */
  let seek = null;
  let followed;
  /** To the hit in row `seek`, far down a long line too, once the line is drawn. */
  function reveal() {
    if (seek === null || !st?.items.has(seek)) return;
    const p = wrapEl?.children[seek];
    (p?.querySelector(".r-hit") ?? p?.querySelector(".r-match") ?? p)?.scrollIntoView({ block: "nearest" });
    seek = null;
    followed = st;
  }
  $effect(() => {
    if (!wrapped) return;
    void version;
    tick().then(() => {
      if (seek !== null) return reveal();
      if (followed === st) return;
      const shown = wrapEl?.querySelector(".r-match");
      shown?.scrollIntoView({ block: "nearest" });
      if (shown) followed = st;
    });
  });

  const step = (by) => ctx.send({ step: [b.id, by] });
  const pickRow = (i, e) => {
    cursor = i;
    if (b.type === "tree") {
      const n = tree.at(i).node;
      // A node the session does nothing with opens or closes (#1358).
      if (n) ctx.pick(b.id, { node: n.id }, e?.currentTarget).then((r) => r?.next === "same" && toggle(n));
    } else ctx.pick(b.id, { row: i }, e?.currentTarget);
  };

  /** A key in this block (`preview_keys`): moves, steps and picks; the rest is the view's. */
  function keydown(e) {
    const k = keyString(e);
    // A key the block has no use for goes on to the buttons.
    const act = keyAct(b, k, ctx.view);
    if (!act || e.target !== el) return;
    moved = true;
    revealTo = null;
    const n = rows.length;
    const screen = Math.max(1, Math.floor(height / ROW) - 1);
    const to = (i) => (cursor = Math.max(0, Math.min(n - 1, i)));
    // A text the session wraps has no cursor: the keys scroll it.
    if (wrapped && !ownWrap && (act.move || act.screen || act.ends !== undefined)) {
      if (act.ends !== undefined) wrapEl.scrollTop = act.ends ? wrapEl.scrollHeight : 0;
      else wrapEl.scrollBy(0, act.move ? act.move[1] * ROW : act.screen * wrapEl.clientHeight);
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (n === 0 && (act.move || act.screen || act.ends !== undefined || act === "pick") && ["text", "bytes", "table", "tree"].includes(b.type)) return;
    if (act === "wrap") toggleWrap();
    else if (act === "numbers") numbersOff = !numbersOff;
    else if (act === "goto") (goingTo = ""), tick().then(() => el.querySelector(".goto")?.focus());
    // The pager runs in a terminal: the desktop app has none to run it in.
    else if (act === "pager") ctx.say(t("preview.pager_terminal_app"));
    else if (act.side && !wrapped) scrollLines(act.side);
    else if (act.step) step(act.step);
    else if (act.steps) step({ by: act.steps * screen });
    else if (act.tab && b.labels.length) chooseTab(around(shownTab, act.tab, b.labels.length));
    // A picture's parts, one after the other; what the cursor is on is said below.
    else if (b.type === "picture" && act.move) ctx.say(b.regions[(region = around(Math.min(region, b.regions.length - 1), act.move[0], b.regions.length))].tip);
    else if (b.type === "picture" && act === "pick") ctx.pick(b.id, { region: Math.min(region, b.regions.length - 1) }, el);
    else if (b.type === "grid" && (act.move || act.edge)) {
      const [right, low] = [b.columns - 1, b.rows - 1];
      const edge = (to, at, last) => (to < 0 ? 0 : to > 0 ? Math.max(0, last) : at);
      cell = act.edge
        ? [edge(act.edge[0], cell[0], right), edge(act.edge[1], cell[1], low)]
        : [Math.max(0, Math.min(right, cell[0] + act.move[0])), Math.max(0, Math.min(low, cell[1] + act.move[1]))];
      // The board may be scrolled in a low pane: the cursor stays in sight (#1998).
      tick().then(() => el.querySelector(".cur")?.scrollIntoView({ block: "nearest", inline: "nearest" }));
    }
    // A board that steps has no cursor: Enter picks the position shown (`item` 0).
    else if (b.type === "grid" && act === "pick") ctx.pick(b.id, b.steps ? { item: 0 } : { cell }, b.steps ? el : el.querySelector(".cur"));
    else if (act.move) to(cursor + act.move[1]);
    else if (act.screen) to(cursor + act.screen * screen);
    else if (act.ends !== undefined) to(act.ends ? n - 1 : 0);
    else if (act.open !== undefined && tree) {
      // → opens the node; ← closes it, or goes to its parent.
      const at = tree.at(cursor);
      if (act.open || st.open.has(at.node?.id)) toggle(at.node, act.open);
      else if (at.parent !== null) for (let i = cursor - 1; i >= 0; i--) if (tree.at(i).node?.id === at.parent) return void (to(i), e.preventDefault(), e.stopPropagation());
    } else if (act.column) sideways(act.column); else if (act === "sort") {
      const [c, d] = nextSort(b.sorted, b.columns.length);
      ctx.send({ sort: [b.id, c, d] });
    } else if (act === "filter") {
      filtering = true;
      tick().then(() => el.querySelector(".filter")?.focus());
    } else if (act.hit) hit(act.hit);
    // Enter on a line with a link follows it (a web address asks first), as in the terminal app.
    else if (act === "pick" && b.type === "text" && (!wrapped || ownWrap) && lineLink(st.items.get(cursor)) !== undefined) ctx.follow(lineLink(st.items.get(cursor)));
    else if (act === "pick" && (b.type === "table" || b.type === "text" || b.type === "tree")) pickRow(cursor, { currentTarget: el.querySelector(".cursor") });
    else if (act === "pick" && (b.type === "timeline" || b.type === "pager")) ctx.pick(b.id, { item: b.current }, el);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** A link's tooltip: where it goes, and Enter where it follows it (on a text's line, or on the
   *  link itself where Tab reaches it: a note, a wrapped text). */
  const linkKeys = $derived(b?.type === "text" || b?.type === "note");
  const linkTip = (l) => {
    // A file's name may turn the text around it: such marks are drawn, not obeyed.
    const to = isWeb(l) ? shownLink(l) : l.replace(/[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu, "\ufffd");
    return linkKeys ? `${to} · Enter` : to;
  };

  /** The wheel turned up with the cursor on a text's last row (where following keeps it): the
   *  cursor goes up with it, so the session hears the user left the end (#1457). */
  function wheelUp(e) {
    const n = count();
    if (b.type !== "text" || e.shiftKey || !view.follow || e.deltaY >= 0 || n === 0 || cursor !== n - 1) return;
    e.preventDefault();
    moved = true;
    cursor = Math.max(0, cursor - Math.max(1, Math.round(-e.deltaY / ROW)));
  }

  /** N and Shift+N: the next or the previous row or line that matches the query. */
  function hit(by) {
    const go = (hits) => {
      const next = nextHit(hits, cursor, by);
      if (next === undefined) return ctx.say(t("preview.no_more_hits"));
      cursor = next;
      // A wrapped line: to the hit in it, far down a long one too.
      if (wrapped) (seek = next), tick().then(reveal);
    };
    if (st.hits) return go(st.hits);
    ctx.fetch(b.id, b.revision, { hits: [0, 10_000] }).then((r) => r?.hits && go((st.hits = r.hits)));
  }

  // A button with a prompt: its line, typed in the block.
  let prompting = $state(null);
  /** What had the focus before the prompt opened: it takes it back after Enter or Esc, so the
   *  keys stay in the view (the board, for a move typed with m), not on the panels behind. */
  let before = null;
  function back(id) {
    const was = before;
    before = null;
    tick().then(() => {
      const view = el?.closest(".blocks");
      const to = was?.isConnected && view?.contains(was) && was !== document.body ? was : el?.querySelector(`[data-button="${CSS.escape(id)}"]`);
      (to ?? view?.querySelector("[data-index][tabindex='0']"))?.focus();
    });
  }
  let typed = $state("");
  /** The prompt's line as it opens; not again when a late view comes while the user types. */
  let ready = false;
  const openLine = (input) =>
    untrack(() => {
      input.focus();
      input.setSelectionRange(...promptSelection(typed, ready));
      if (!ready) input.scrollLeft = input.scrollWidth;
    });
  let filter = $state("");
  // A table's query box shows the query the session has, so a filter set before
  // Back is still there after it. Only when the session's query changes: a view that comes by
  // tick before a typed filter is sent still has the old one, and must not empty the box.
  let lastTyped;
  $effect(() => {
    const now = b?.query ?? "";
    if (b?.type !== "table" || now === lastTyped) return;
    lastTyped = now;
    if (document.activeElement !== el?.querySelector(".filter")) filter = now;
  });
  /** The filter box: always for a table with a query, after / for the others. */
  let filtering = $state(false);
  let filterWait;
  function query(v) {
    clearTimeout(filterWait);
    filterWait = setTimeout(() => ctx.send({ query: [b.id, v] }), 250);
  }
  /** Enter in a text's search box: the query now, and to its first hit (`/` in the terminal
   *  app). */
  async function search() {
    clearTimeout(filterWait);
    await ctx.send({ query: [b.id, filter] });
    await tick();
    st.hits = null;
    if (filter) hit(0);
  }
  /** Enter or Esc in the filter box: the keys back to the block (Esc also closes the box). */
  function filterKey(ev) {
    if (ev.key !== "Enter" && ev.key !== "Escape") return;
    ev.preventDefault();
    ev.stopPropagation();
    if (ev.key === "Escape" && (b.query ?? null) === null) {
      // The box goes, and its filter with it: no filter stays on unseen.
      filtering = false;
      if (filter) query((filter = ""));
    }
    if (ev.key === "Enter" && b.type === "text") search();
    el.focus();
  }
  const takesKeys = $derived(["text", "bytes", "table", "tree", "grid", "pager", "timeline", "tabs"].includes(b?.type) || (b?.type === "picture" && b?.regions.length > 0));
  // Tabs with the same labels open where the user last chose, in any file, unless the view shows
  // another than its first (Tree or Sunburst sticks, as the views had it).
  const tabsKey = $derived(b?.type === "tabs" ? b.labels.join("\u0001") : "");
  const shownTab = $derived.by(() => {
    const n = b?.children?.length ?? 0;
    if (tab >= 0 && tab < n) return tab;
    const was = ctx.builtIn && (b?.shown ?? 0) === 0 ? chosenTabs.get(tabsKey) : undefined;
    return was !== undefined && was < n ? was : (b?.shown ?? 0);
  });
  function chooseTab(i) {
    tab = i;
    if (ctx.builtIn) chosenTabs.set(tabsKey, i);
  }
  /** A grid's cells start past its labels: every item is placed, so the arrows can lie over them. */
  const gx = $derived(b?.row_labels?.length ? 1 : 0);
  const gy = $derived(b?.column_labels?.length ? 1 : 0);
  /** A grid drawn as a game's board (`boardOf`), in the board colours of `[chess] board` for
   *  the theme (chess_looks, as the games view had them): light and dark squares, or a shogi or
   *  xiangqi board's wood and ink. */
  const board = $derived(b?.type === "grid" ? boardOf(b.cells, b.points) : "");
  /** A Go board names its columns below too and its rows at the right, as the Go view did. */
  const goBoard = $derived(board === "go");
  /** A shogi board drawn from Gote's side (its ranks 九 to 一 from the top): Sente's tiles point
   *  down then, Gote's up. */
  const shogiFlipped = $derived(board === "shogi" && b.row_labels?.[0] === "九");
  let looks = $state(null);
  $effect(() => {
    if (!board || board === "cards") return;
    const theme = ui.theme;
    // Settings saved: the board as they say now.
    void ui.cfg;
    invoke("chess_looks", { theme }).then(
      (l) => (looks = l),
      () => (looks = null),
    );
  });
  const wood = $derived(board === "shogi" || board === "xiangqi");
  const colours = $derived(looks?.colours ?? (wood ? ["#e8c88a", "#5a4020"] : ["#eeeed2", "#769656"]));
  /** A cell as a screen reader says it: its square (a1, 九一) and what stands on it, by a
   *  character readers name (♔ "white chess king", ⛂ "black draughts man", 帥), never the raw
   *  code. */
  const DRAUGHTS = { wM: "⛀", wK: "⛁", bM: "⛂", bK: "⛃" };
  function cellName(c, r, s) {
    const square = `${b.column_labels?.[c] ?? ""}${b.row_labels?.[r] ?? ""}`;
    const what = s.tip ?? (board === "draughts" ? (DRAUGHTS[s.text] ?? s.text) : s.text);
    return [square, what].filter(Boolean).join(" ");
  }
  // A picture fits the room it has, both ways (#1358); in a view as high as what it shows
  // (`ctx.fit`), at most 60% of the window's height, as the panels' pictures.
  const room = $derived(ctx.fit ? (innerHeight.current ?? 0) * 0.6 : height);
  const scale = $derived(b?.type === "picture" && b?.width ? Math.min(1, (width || b?.width) / b?.width, b?.height ? (room || b.height) / b.height : 1) : 1);
</script>

<!-- A text line: a span the session marks pickable (a log's column value, a fold's marker) is a
     button that picks it. -->
{#snippet textSpans(line, row)}
  {#each line ?? [] as s, k (k)}{#if s.l !== undefined}<button class="link r-{s.r}" title={linkTip(s.l)} onclick={() => ctx.follow(s.l)}>{s.t}</button>{:else if (version, st.marks.get(tkey({ span: [row, k] })) ?? 0) & PICKABLE}<button class="pick r-{s.r}" onclick={(ev) => (ev.stopPropagation(), (cursor = row), ctx.pick(b.id, { span: [row, k] }, ev.currentTarget))}>{s.t}</button>{:else}<span class="r-{s.r}">{s.t}</span>{/if}{/each}
{/snippet}

{#snippet spans(line)}
  {#each line ?? [] as s, i (i)}{#if s.l !== undefined}<button class="link r-{s.r}" title={linkTip(s.l)} onclick={() => ctx.follow(s.l)}>{s.t}</button>{:else}<span class="r-{s.r}">{s.t}</span>{/if}{/each}
{/snippet}

{#if b}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
  <div class="blk {b.type}" class:nonums={numbersOff} data-index={index} data-type={b.type} data-links={(wrapped && !ownWrap) || !takesKeys || undefined} tabindex={takesKeys ? 0 : undefined} bind:this={el} bind:clientWidth={width} bind:clientHeight={height} onkeydown={keydown}>
    {#if goingTo !== null}<input class="filter goto" inputmode="numeric" placeholder={t("viewer.go_to_line")} aria-label={t("viewer.go_to_line")} bind:value={goingTo} onkeydown={goKey} onblur={() => (goingTo = null)} spellcheck="false" />{/if}
    {#if b.type === "note"}
      {#each b.lines as line, i (i)}<p>{@render spans(line)}</p>{/each}
    {:else if b.type === "fields"}
      <dl>{#each b.pairs as [k, v, r], i (i)}<dt>{k}</dt><dd class="r-{r ?? 'plain'}">{v}</dd>{/each}</dl>
    {:else if wrapped}
      <!-- Prose (a mail's body, a book's text: core's PROSE) in the app's font; all else in the code font. -->
      {#if filtering}<input class="filter" placeholder={t("preview.filter")} aria-label={t("preview.filter")} bind:value={filter} oninput={() => query(filter)} onkeydown={filterKey} spellcheck="false" />{/if}
      <div class="lines wrapped" class:prose={b.language === "prose"} bind:this={wrapEl}>
        {#each Array.from({ length: b.count?.n ?? 0 }) as _, i (i)}
          {@const v = (version, st.items.get(i))}
          <!-- A text the user wrapped keeps its line numbers and colours. -->
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
          {#if ownWrap}<p class="wline numbered {marked({ row: i })}" class:cursor={i === cursor} onclick={() => ((moved = true), (cursor = i))} ondblclick={(ev) => pickRow(i, ev)}><span class="no" style:min-width={noW}>{(version, st.numbers?.get(i)) ?? i + 1}</span>{#if v?.html !== undefined}<span class="hljs">{@html v.html}</span>{:else}<span>{#if v}{@render textSpans(v, i)}{/if}</span>{/if}</p>
          {:else}<p class="wline {marked({ row: i })}">{#if v}{@render spans(v)}{/if}</p>{/if}
        {/each}
      </div>
    {:else if b.type === "text" || b.type === "bytes"}
      {#if filtering}<input class="filter" placeholder={t("preview.filter")} aria-label={t("preview.filter")} bind:value={filter} oninput={() => query(filter)} onkeydown={filterKey} spellcheck="false" />{/if}
      <!-- The header (a log's column names), above the lines and scrolled sideways with them. -->
      {#if b.header}<div class="headwrap"><div class="line headline" style:transform="translateX(-{headLeft}px)"><span class="no" style:min-width={noW}></span><span>{b.header}</span></div></div>{/if}
      <Rows class="lines" items={rows} rowH={ROW} {cursor} onrange={b.type === "text" ? fetchRange : fetchBytes} onwheel={wheelUp} style="--longest: calc({(version, st.longest ?? 0)}ch + {noW} + 1ch)">
        {#snippet row(e, i)}
          <div class="line {marked({ row: i })}" class:cursor={i === cursor} role="presentation" onclick={() => ((moved = true), (cursor = i))} ondblclick={(ev) => b.type === "text" && pickRow(i, ev)}>
            {#if b.type === "bytes"}
              {#if e.v}<span class="no">{e.v[0]}</span> <span>{e.v[1]}</span> <span class="r-dim">{e.v[2]}</span>{/if}
            {:else}
              <!-- highlight.js's HTML: it escapes the text, so nothing in the file is read as HTML. -->
              <span class="no" style:min-width={noW}>{(version, st.numbers?.get(i)) ?? i + 1}</span>{#if e.v?.html !== undefined}<span class="hljs">{@html e.v.html}</span>{:else if e.v}<span>{@render textSpans(e.v, i)}</span>{/if}
            {/if}
          </div>
        {/snippet}
      </Rows>
      {#if b.count && !b.count.exact}<p class="more">{t("preview.at_least", { count: countText(b.count).slice(0, -1) })}</p>{/if}
    {:else if b.type === "table" || b.type === "tree"}
      {#if (b.query ?? null) !== null || filtering}<input class="filter" placeholder={t("preview.filter")} aria-label={t("preview.filter")} bind:value={filter} oninput={() => query(filter)} onkeydown={filterKey} spellcheck="false" />{/if}
      <div class="grid-a11y" role={b.type === "table" ? "grid" : "treegrid"} aria-label={view.title || undefined} aria-rowcount={b.count?.n ?? 0}>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="headbar" onwheel={wheelSideways}>
      <div class="head" role="row">
        {#if b.type === "tree"}<span class="label"></span>{/if}
        {#each shownCols as c, k (k + left)}
          {@const j = k + left}
          {@const on = b.sorted?.[0] === j}
          <button class="col" role="columnheader" style:flex={colFlex(j)} aria-sort={on ? (b.sorted[1] ? "descending" : "ascending") : "none"} onclick={() => ctx.send({ sort: [b.id, j, on ? !b.sorted[1] : false] })}>{c}{#if on}{b.sorted[1] ? " ▼" : " ▲"}{/if}</button>
        {/each}
      </div>
        <!-- The columns to the left and right, shown where they apply (← →, #1561). -->
        {#if b.type === "table" && b.columns.length > 1}
          <span class="sideways">
            <button disabled={left === 0} title="{t('preview.key.columns')} (←)" aria-label="{t('preview.key.columns')} (←)" onclick={() => sideways(-1)}>‹</button>
            <button disabled={left === b.columns.length - 1} title="{t('preview.key.columns')} (→)" aria-label="{t('preview.key.columns')} (→)" onclick={() => sideways(1)}>›</button>
          </span>
        {/if}
      </div>
      <Rows class="lines" items={rows} rowH={ROW} {cursor} onrange={b.type === "tree" ? fetchTree : fetchRange} onwheel={wheelSideways}>
        {#snippet row(e, i)}
          <!-- The block's own keys move the cursor and pick (Enter): a row takes no keys itself. -->
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
          <div class="line trow {b.type === 'tree' && e.node ? marked({ node: e.node.id }) : marked({ row: i })}" class:cursor={i === cursor} role="row" onclick={() => ((moved = true), (revealTo = null), (cursor = i))} ondblclick={(ev) => pickRow(i, ev)}>
            {#if b.type === "tree"}
              <span class="label" style:padding-left="{Math.min(e.depth, 32)}em">
                {#if e.node?.count.n}<button class="fold" aria-expanded={st.open.has(e.node.id)} onclick={(ev) => (ev.stopPropagation(), toggle(e.node))}>{st.open.has(e.node.id) ? "▾" : "▸"}</button>{:else}<span class="fold"></span>{/if}
                {#if e.node}{@render spans(e.node.label)}{/if}
              </span>
              {#each b.columns as _, j (j)}<span class="cell" role="gridcell">{e.node?.cells[j] ?? ""}</span>{/each}
            {:else}
              {#each shownCols as _, k (k + left)}{@const j = k + left}<span class="cell" role="gridcell" style:flex={colFlex(j)}>{#if e.v}{@render spans(e.v[j])}{/if}</span>{/each}
            {/if}
          </div>
        {/snippet}
      </Rows>
      </div>
    {:else if b.type === "picture"}
      {@const src = (version, b.source?.tiles !== undefined || st.broken ? null : st.url)}
      <!-- A picture of a file whose size is not known here (an SVG): as large as it is, within the pane. -->
      <!-- A file shown by its path keeps its own size and turn (a phone photo's orientation), within the pane. -->
      {@const natural = !!b.source?.path}
      <div class="pic checker" style:width={b.width && !natural ? `${b.width * scale}px` : null} style:height={b.height && !natural ? `${b.height * scale}px` : null}>
        {#if src}
          <!-- An SVG a program drew (a diagram, a map) on white, as drawn for paper; the user's own SVG on
               the checker, as any picture (#1573). Hidden until loaded:
               WebKit paints an SVG <img> still loading its @font-face fonts (D2's) without its text
               and does not paint it again when they arrive (#882). -->
          {@const svg = b.source?.mime === "image/svg+xml"}
          <img src={src} alt={b.alt} class:natural class:svg={svg && b.source.made} class:loading={svg} style:width={b.width && !natural ? "100%" : null} style:height={b.width && !natural ? "100%" : null} onload={(ev) => ev.currentTarget.classList.remove("loading")} onerror={(ev) => (ev.currentTarget.classList.remove("loading"), (st.broken = true), version++)} />
        {:else if b.source?.tiles !== undefined}
          <!-- Until its first tile comes (a plugin's SVG can take 2 seconds to draw), its alt text, as for a file. -->
          {#if (version, tiles.length > 0 && !tiles.some((tl) => st.items.has(`tile ${tl.key}`)))}<p class="more">{b.alt || t("preview.reading")}</p>{/if}
          {#each tiles as tl (tl.key)}
            {@const url = (version, st.items.get(`tile ${tl.key}`))}
            {@const px = tl.side * 2 ** tl.level * scale}
            {#if url}<img class="tile" src={url} alt="" style:left="{tl.c * px}px" style:top="{tl.r * px}px" style:width="{px}px" />{/if}
          {/each}
        {:else}
          <p class="more">{b.alt}</p>
        {/if}
        {#each b.regions as { x, y, width: w, height: h, tip }, i (i)}
          <button class="region {marked({ region: i })}" class:cur={i === region} tabindex="-1" title={tip} aria-label={tip} style:left="{x * scale}px" style:top="{y * scale}px" style:width="{w * scale}px" style:height="{h * scale}px" onclick={(ev) => (el.focus(), (region = i), ctx.pick(b.id, { region: i }, ev.currentTarget))}></button>
        {/each}
      </div>
    {:else if b.type === "pager" || b.type === "timeline"}
      <div class="steps">
        <button title="{t('action.home')} (Home)" aria-label={t("action.home")} onclick={() => step("first")}>⏮</button>
        <button title="{t('editor.previous')} (←)" aria-label={t("editor.previous")} onclick={() => step({ by: -1 })}>◀</button>
        <span>{t(b.type === "pager" ? "preview.page_of" : "preview.step", { n: b.current + 1, count: countText(b.count) })}</span>
        <button title="{t('editor.next')} (→)" aria-label={t("editor.next")} onclick={() => step({ by: 1 })}>▶</button>
        <button title="{t('action.end')} (End)" aria-label={t("action.end")} onclick={() => step("last")}>⏭</button>
      </div>
      {#if b.type === "pager"}
        {#if page?.blocks?.[0]}<div class="page"><Block view={page} index={0} {ctx} depth={depth + 1} /></div>{:else}<p class="more">{t("preview.reading")}</p>{/if}
      {:else}
        <Rows class="lines" items={rows} rowH={ROW} cursor={b.current} onrange={fetchRange}>
          {#snippet row(e, i)}
            <div class="line {marked({ item: i })}" class:cursor={i === b.current} role="presentation" onclick={(ev) => ctx.pick(b.id, { item: i }, ev.currentTarget)}>
              <span class="no">{i + 1}</span>{#if e.v}{@render spans(e.v)}{/if}
            </div>
          {/snippet}
        </Rows>
      {/if}
    {:else if b.type === "grid"}
      <!-- A game's board takes the width it is given, as the games view's did. -->
      <div class="gridbox" class:fill={board && board !== "cards"}>
      <div class="grid {board}" role="group" aria-label={board ? t("preview.board") : undefined} class:points={b.points} style:--cols={b.columns + (b.row_labels.length ? 1 : 0) + (goBoard ? 1 : 0)} style:--light={colours[0]} style:--dark={colours[1]} style:grid-template-columns="{b.row_labels.length ? 'auto ' : ''}repeat({b.columns}, {board === 'cards' ? 'auto' : 'var(--cell)'}){goBoard && b.row_labels.length ? ' auto' : ''}">
        {#if b.column_labels.length}
          {#each b.column_labels as l, j (j)}<span class="glabel" style:grid-row="1" style:grid-column={j + 1 + gx}>{l}</span>{/each}
        {/if}
        {#if board === "xiangqi" && b.points}
          <!-- Under the points: the board's lines, the river only the edge files cross, the
               palaces' diagonals. -->
          <svg class="xq" viewBox="0 0 {b.columns} {b.rows}" preserveAspectRatio="none" aria-hidden="true"
            style:grid-column="{1 + gx} / span {b.columns}" style:grid-row="{1 + gy} / span {b.rows}">
            {#each Array.from({ length: b.rows }) as _, y (y)}<line x1="0.5" y1={y + 0.5} x2={b.columns - 0.5} y2={y + 0.5} />{/each}
            {#each Array.from({ length: b.columns }) as _, x (x)}
              {#if x === 0 || x === b.columns - 1 || b.rows !== 10}<line x1={x + 0.5} y1="0.5" x2={x + 0.5} y2={b.rows - 0.5} />
              {:else}<line x1={x + 0.5} y1="0.5" x2={x + 0.5} y2="4.5" /><line x1={x + 0.5} y1="5.5" x2={x + 0.5} y2="9.5" />{/if}
            {/each}
            {#if b.columns === 9 && b.rows === 10}
              {#each [[3, 0, 5, 2], [5, 0, 3, 2], [3, 7, 5, 9], [5, 7, 3, 9]] as [x1, y1, x2, y2], k (k)}<line class="thin" x1={x1 + 0.5} y1={y1 + 0.5} x2={x2 + 0.5} y2={y2 + 0.5} />{/each}
              <text x="2.5" y="5.17" text-anchor="middle">楚 河</text>
              <text x="6.5" y="5.17" text-anchor="middle">漢 界</text>
            {/if}
          </svg>
        {/if}
        {#if goBoard}
          <!-- Under the points: the lines, the edges thicker, and the star points. -->
          <svg class="gol" viewBox="0 0 {b.columns} {b.rows}" preserveAspectRatio="none" aria-hidden="true"
            style:grid-column="{1 + gx} / span {b.columns}" style:grid-row="{1 + gy} / span {b.rows}">
            {#each Array.from({ length: b.rows }) as _, y (y)}<line class:edge={y === 0 || y === b.rows - 1} x1="0.5" y1={y + 0.5} x2={b.columns - 0.5} y2={y + 0.5} />{/each}
            {#each Array.from({ length: b.columns }) as _, x (x)}<line class:edge={x === 0 || x === b.columns - 1} x1={x + 0.5} y1="0.5" x2={x + 0.5} y2={b.rows - 0.5} />{/each}
            {#each b.cells as x, i (i)}{#if x?.[0] === "go:+"}<circle cx={(i % b.columns) + 0.5} cy={Math.floor(i / b.columns) + 0.5} r="0.1" />{/if}{/each}
          </svg>
          {#if b.column_labels.length}
            {#each b.column_labels as l, j (j)}<span class="glabel" style:grid-row={b.rows + 1 + gy} style:grid-column={j + 1 + gx}>{l}</span>{/each}
          {/if}
        {/if}
        {#if board === "backgammon"}
          <!-- Under the checkers: the points as triangles from each edge, in the board's two
               colours by turns; the bar and the trays in the dark one (`preview::backgammon`). -->
          <svg class="bgl" viewBox="0 0 {b.columns} {b.rows}" preserveAspectRatio="none" aria-hidden="true"
            style:grid-column="{1 + gx} / span {b.columns}" style:grid-row="{1 + gy} / span {b.rows}">
            {#each [6, 13] as x (x)}<rect class="frame" x={x} y="0" width="1" height={b.rows} />{/each}
            {#each Array.from({ length: b.columns }) as _, x (x)}
              {#if x !== 6 && x !== 13}
                <polygon class:alt={x % 2 === 1} points="{x},1 {x + 1},1 {x + 0.5},{(b.rows - 1) / 2}" />
                <polygon class:alt={x % 2 === 0} points="{x},{b.rows - 1} {x + 1},{b.rows - 1} {x + 0.5},{(b.rows + 1) / 2}" />
              {/if}
            {/each}
          </svg>
        {/if}
        {#each Array.from({ length: b.rows }) as _, r (r)}
          {#if b.row_labels.length}<span class="glabel" style:grid-row={r + 1 + gy} style:grid-column="1">{b.row_labels[r]}</span>{/if}
          {#if goBoard && b.row_labels.length}<span class="glabel" style:grid-row={r + 1 + gy} style:grid-column={b.columns + 1 + gx}>{b.row_labels[r]}</span>{/if}
          {#each Array.from({ length: b.columns }) as _, c (c)}
            {@const x = b.cells[r * b.columns + c]}
            {@const s = symbol(x?.[0])}
            <button class="gcell {markClasses(x?.[1] ?? 0)} {tintClass(x?.[2])}" style:grid-row={r + 1 + gy} style:grid-column={c + 1 + gx} class:dark={!b.points && (r + c) % 2 === 1} class:occupied={s.src || s.cls.startsWith("stone")} class:cur={!b.steps && cell[0] === c && cell[1] === r} tabindex="-1" title={s.tip} aria-label={cellName(c, r, s)} onclick={(ev) => (el.focus(), (cell = [c, r]), ctx.pick(b.id, { cell: [c, r] }, ev.currentTarget))}>
              {#if s.src}<img class="art" class:turn={!!s.turn !== shogiFlipped} src={s.src} alt={s.text} draggable="false" />
              {:else if board === "cards"}
                {@const cw = cardWords(s.text)}
                <span class="words" class:lines={cw.lines}>{#each cw.words as w, k (k)}<span class:red={w.red}>{w.t}</span>{/each}</span>
              {:else}<span class={s.cls}>{s.text}</span>{/if}
            </button>
          {/each}
        {/each}
        {#if b.arrows.length}
          <!-- Over the cells: placed in the grid's own tracks, past the labels. -->
          <svg class="arrows" viewBox="0 0 {b.columns} {b.rows}" preserveAspectRatio="none" aria-hidden="true"
            style:grid-column="{1 + gx} / span {b.columns}" style:grid-row="{1 + gy} / span {b.rows}">
            <defs><marker id="head-{b.id}" viewBox="0 0 10 10" refX="6" refY="5" markerWidth="3" markerHeight="3" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="context-stroke" /></marker></defs>
            {#each b.arrows as { from: [c0, r0], to: [c1, r1], tint }, i (i)}<line class={tintClass(tint)} x1={c0 + 0.5} y1={r0 + 0.5} x2={c1 + 0.5} y2={r1 + 0.5} marker-end="url(#head-{b.id})" />{/each}
          </svg>
        {/if}
      </div>
      </div>
    {:else if b.type === "buttons"}
      <div class="buttons">
        {#each b.buttons as x, i (i)}
          {#if prompting === x.id}
            <input {@attach openLine} placeholder={x.prompt} aria-label={x.prompt} bind:value={typed}
              onkeydown={(ev) => {
                if (ev.key === "Enter") ((prompting = null), ctx.send({ press: [x.id, typed] }));
                else if (ev.key === "Escape") prompting = null;
                else return;
                ev.preventDefault();
                ev.stopPropagation();
                back(x.id);
              }} />
          {:else}
            <button data-button={x.id} data-prompt={x.prompt ? "" : undefined} disabled={!x.enabled} title={x.key ? `${x.tip || x.prompt || x.label} (${keyShown(x.key)})` : x.tip || x.prompt || x.label} onclick={() => (x.prompt ? ((before = document.activeElement), (prompting = x.id), (ready = x.ready), (typed = x.value ?? "")) : ctx.send({ press: [x.id, null] }))}>{x.label}{#if x.key}<kbd>{keyShown(x.key)}</kbd>{/if}</button>
          {/if}
        {/each}
      </div>
    {:else if b.type === "choice"}
      <label class="choice">{b.label}
        <select value={b.chosen} onchange={(ev) => ctx.send({ choose: [b.choice, +ev.currentTarget.value] })}>
          {#each b.options as o, i (i)}<option value={i}>{o}</option>{/each}
        </select>
      </label>
    {:else if b.type === "media"}
      {@const url = (version, st.url)}
      <!-- A song or video: only a whole file on disk, by its path, through the app's file protocol
           (`Media.svelte`), never what is in the store. Without GStreamer's plugins a player
           would take the whole page down: said instead, with the file's own app a click away
           (`media_missing`). A codec the player lacks: the session is told, and shows the frame
           or waveform instead. -->
      {#if /^(audio|video)\//.test(b.mime)}
        {#if ui.cfg?.media_missing}
          <p class="more">{ui.cfg.media_missing}{#if b.path} <button class="link" onclick={() => invoke("open_path", { path: b.path }).catch((err) => (ui.status = String(err)))}>{t("preview.media_open")}</button>{/if}</p>
        {:else if !b.path}<p class="more">{t("preview.media_not_here")}</p>
        {:else}<Media video={b.mime.startsWith("video/")} url={convertFileSrc(b.path)} size={b.end - b.start} path={b.path} poster={b.poster ? convertFileSrc(b.poster) : undefined} label={b.alt} onerror={() => ctx.send({ unplayable: b.id })} />
        {/if}
      {:else if !url}<p class="more">{b.alt || t("preview.reading")}</p>
      {:else if b.mime.startsWith("image/")}<img src={url} alt={b.alt} />
      {:else if b.mime.startsWith("font/") && family}
        <div class="font" style:font-family="'{family}'">
          <p style:font-size="2.6em">{t("preview.font_sample1")}</p>
          <p style:font-size="1.6em">{t("preview.font_sample2")}</p>
          <p style:font-size="1.1em">ABCDEFGHIJKLMNOPQRSTUVWXYZ<br />abcdefghijklmnopqrstuvwxyz<br />0123456789 &amp;@#$%*(){"{}"}[]&lt;&gt;?!</p>
          <p style:font-size="0.85em">{t("preview.font_sample3")}</p>
        </div>
      <!-- The platform's own PDF viewer, as for any PDF the panels show: its file, not a copy. -->
      {:else if b.mime === "application/pdf" && b.path}<iframe class="pdf" src={url} title={b.alt}></iframe>
      {:else if b.mime === "application/pdf"}<iframe src={url} title={b.alt} sandbox=""></iframe>
      {:else}<p class="more">{b.alt}</p>{/if}
    {:else if b.type === "tabs"}
      <div class="tabs" role="tablist">
        {#each b.labels as l, i (i)}<button role="tab" class:on={i === shownTab} aria-selected={i === shownTab} onclick={() => chooseTab(i)}>{l}</button>{/each}
      </div>
      {#if b.children[shownTab] !== undefined}<div class="tabbody">{#key childKeys(view, [b.children[shownTab]])[0]}<Block {view} index={b.children[shownTab]} {ctx} depth={depth + 1} />{/key}</div>{/if}
    {:else if b.type === "split"}
      <div class="split" class:across={b.across}>
        <!-- Short parts (buttons, a choice, a note) take the height they need in a column, so
             buttons that wrap never cover the part below (#1358), as does a share of 0 (a row of
             buttons); the rest share what is left, but keep 4em each: where that is more than
             there is, the part around this split scrolls (#1998). -->
        {#each b.children as c, i (keys[i])}<div class="part" style:flex={ownHeight(c, i) ? "0 0 auto" : `${b.shares[i] ?? 1} 1 0`} style:min-height={b.across || ownHeight(c, i) ? null : "4em"}><Block {view} index={c} {ctx} depth={depth + 1} /></div>{/each}
      </div>
    {:else if b.type === "web"}
      <!-- The sealed web view (#1348) mounts here, given as `web` to Blocks.svelte. -->
      {#if ctx.web}{@render ctx.web(b, ctx)}{:else}<div class="web-hook" data-entry={b.entry}></div>{/if}
    {/if}
  </div>
{/if}

<style>
  .blk { min-height: 0; display: flex; flex-direction: column; outline: none; position: relative; }
  .blk:focus-visible { box-shadow: inset 0 0 0 1px var(--accent-bg); }
  .text, .bytes, .table, .tree, .timeline, .tabs, .split, .pager, .web { flex: 1; }
  p { margin: 0.2em 0; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 0 0.8em; margin: 0; }
  /* Fields and notes in a share too small for them scroll, never over the part below. */
  .blk.fields, .blk.note { overflow: auto; }
  dt { color: var(--hidden-fg); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .blk :global(.lines) { flex: 1; overflow: auto; font-family: var(--mono-font); min-height: 4em; }
  .line { height: 20px; line-height: 20px; white-space: pre; overflow: hidden; display: flex; gap: 0.6em; }
  /* A text's or hex view's lines are as wide as they are: the list scrolls sideways (#1571). */
  .text .line, .bytes .line { width: max-content; min-width: max(100%, var(--longest, 0px)); box-sizing: border-box; }
  .wline.numbered { display: flex; gap: 0.6em; }
  .wline.cursor { background: var(--cursor-bg); color: var(--cursor-fg); --alert-fg: var(--cursor-alert-fg); }
  .wrapped { line-height: 1.5; }
  .wline { margin: 0 0 0.3em; white-space: pre-wrap; overflow-wrap: anywhere; }
  /* A blank line keeps its height: the gap between a mail's paragraphs (#1573). */
  .wline { min-height: 1em; }
  .blk :global(.lines.wrapped.prose) { font-family: inherit; }
  .wline .r-match { background: var(--cursor-bg); color: var(--cursor-fg); border-radius: 2px; }
  .line.cursor { background: var(--cursor-bg); color: var(--cursor-fg); --alert-fg: var(--cursor-alert-fg); }
  .no { flex: none; color: var(--hidden-fg); min-width: 4ch; text-align: right; user-select: none; }
  .grid-a11y { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .head { display: flex; gap: 0.6em; border-bottom: 1px solid var(--border-fg); }
  .col { all: unset; cursor: pointer; flex: 1; font-weight: bold; min-width: 0; box-sizing: border-box; overflow: hidden; text-overflow: ellipsis; white-space: pre; }
  /* A table: columns as wide as their content (`colW`); the table moves by columns, from the
     first one shown (`firstCol`), not by scrolling the rows sideways; the header in the rows'
     font, so the widths agree. */
  /* The header, and beside it the buttons to the columns left and right. */
  .headbar { display: flex; border-bottom: 1px solid var(--border-fg); }
  .headbar .head { flex: 1; min-width: 0; border-bottom: none; }
  .table .head { font-family: var(--mono-font); overflow: hidden; }
  .sideways { flex: none; display: flex; }
  .sideways button { all: unset; cursor: pointer; padding: 0 0.4em; }
  .sideways button:disabled { opacity: 0.35; cursor: default; }
  .cell, .label { flex: 1 1 0; min-width: 0; box-sizing: border-box; overflow: hidden; text-overflow: ellipsis; }
  .fold { all: unset; display: inline-block; width: 1.2em; cursor: pointer; }
  .filter { margin-bottom: 0.3em; }
  .nonums :global(.no) { display: none; }
  .more { color: var(--hidden-fg); font-style: italic; }
  .pic { position: relative; max-width: 100%; }
  .tile { position: absolute; }
  /* A tree's names take most of the row; its columns (a rating, a size) are short (#1573). */
  .tree .label { flex-grow: 3; }
  .tree .cell, .tree .col { min-width: 7em; }
  .region { all: unset; position: absolute; cursor: pointer; }
  .region:hover, .blk.picture:focus-visible .region.cur, .region.selected { outline: 2px solid var(--accent-bg); }
  .steps, .buttons { display: flex; gap: 0.4em; align-items: center; flex-wrap: wrap; }
  /* The block itself (class "buttons" too) is a column: its row of buttons starts at the left. */
  .blk.buttons { align-items: stretch; }
  .page { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: auto; }
  .grid { --cell: 2.4em; display: grid; width: max-content; border: 1px solid var(--border-fg); }
  /* The block itself (class "grid" too) is a column as wide as its part, not the grid of cells. */
  .blk.grid { display: flex; width: auto; border: none; }
  .gridbox.fill { container-type: inline-size; width: 100%; }
  /* A focused board is ringed itself, not the width it may grow to: no empty box beside it (#1573). */
  .blk.grid:focus-visible { box-shadow: none; }
  .blk.grid:focus-visible .grid { outline: 1px solid var(--accent-bg); }
  .grid.chess, .grid.draughts, .grid.shogi, .grid.xiangqi, .grid.go { --cell: clamp(1.8em, calc((100cqi - 2.5em) / var(--cols)), 5em); }
  .gcell { all: unset; position: relative; width: var(--cell); height: var(--cell); display: flex; align-items: center; justify-content: center; cursor: pointer; }
  .gcell.dark { background: color-mix(in srgb, currentColor 15%, transparent); }
  /* The alert's own colour does not read on its shade. */
  .gcell.dark.alert { background: none; }
  .grid.points .gcell { background: linear-gradient(currentColor, currentColor) center / 1px 100% no-repeat, linear-gradient(currentColor, currentColor) center / 100% 1px no-repeat; }
  /* The games' boards, as the games view drew them: squares in the `[chess] board` colours; a
     shogi board of wood with lines of ink; a xiangqi board of wood, its lines drawn under the
     points. */
  .grid.chess .gcell, .grid.draughts .gcell { background: var(--light); }
  .grid.chess .gcell.dark, .grid.draughts .gcell.dark { background: var(--dark); }
  .grid.shogi { gap: 1px; background: var(--dark); border-color: var(--dark); }
  .grid.shogi .gcell, .grid.shogi .glabel { background: var(--light); color: var(--dark); }
  .grid.xiangqi { background: var(--light); color: var(--dark); }
  .grid.xiangqi .gcell { background: none; }
  .xq { pointer-events: none; width: 100%; height: 100%; stroke: var(--dark); stroke-width: 0.04; fill: var(--dark); }
  .xq .thin { stroke-width: 0.03; }
  /* A Go board, as the Go view drew it: wood of the light square, lines of the dark one, the
     stones' pictures, the last stone ringed, the moves that go on from here as red letters. */
  .grid.go { background: var(--light); color: var(--dark); --cell: clamp(1em, calc((100cqi - 4em) / var(--cols)), 3em); }
  .grid.go .gcell { background: none; }
  .grid.go .gcell.tint-red, .grid.go .gcell.last { --hl: transparent; }
  .gol { pointer-events: none; width: 100%; height: 100%; stroke: var(--dark); stroke-width: 0.045; fill: var(--dark); }
  .gol .edge { stroke-width: 0.07; }
  .grid.go .art { width: 96%; height: 96%; }
  .grid.go .code { color: #b00000; font-weight: bold; background: var(--light); border-radius: 50%; padding: 0 0.25em; }
  .grid.go .gcell.last::after { content: ""; position: absolute; width: 36%; height: 36%; border-radius: 50%; box-sizing: border-box; border: calc(var(--cell) * 0.06) solid #f4f4f0; mix-blend-mode: difference; pointer-events: none; }
  .xq text { stroke: none; font-size: 0.5px; }
  /* A backgammon board: felt of the light square, points of the dark one and a shade between,
     the checkers' pictures, their counts and the dice as plain numbers. */
  .grid.backgammon { background: var(--light); color: var(--dark); --cell: clamp(1em, calc((100cqi - 2em) / var(--cols)), 3em); }
  .grid.backgammon .gcell { background: none; }
  .bgl { pointer-events: none; width: 100%; height: 100%; fill: var(--dark); }
  .bgl .alt { fill: color-mix(in srgb, var(--dark) 55%, var(--light)); }
  .bgl .frame { fill: color-mix(in srgb, var(--dark) 80%, black); }
  .grid.backgammon .art { width: 88%; height: 88%; }
  .grid.backgammon .code { font-weight: bold; color: #111; background: rgb(255 255 255 / 0.7); border-radius: 0.25em; padding: 0 0.2em; }
  .art { position: relative; width: 100%; height: 100%; display: block; }
  .grid.xiangqi .art { width: 92%; height: 92%; }
  .art.turn { transform: rotate(180deg); }
  /* Draughts: an empty dark square's number, small in its corner. */
  .grid.draughts .code { position: absolute; left: 0.3em; top: 0.15em; font-size: 0.6em; color: var(--light); }
  /* A bridge table and an auction: cells as wide as their text, hearts and diamonds red. */
  .grid.cards .gcell { width: auto; height: auto; min-width: 2.4em; min-height: 1.6em; padding: 0.2em 0.5em; justify-content: flex-start; }
  .words { position: relative; display: inline-flex; flex-wrap: wrap; gap: 0 0.4em; font-variant-numeric: tabular-nums; }
  .words.lines { flex-direction: column; }
  .red { color: #e0303f; }
  /* What a cell is marked with, over its square and under its piece: a tint, a hit, the last
     move (yellow), the selection (blue), as the games view drew them. */
  .gcell::before { content: ""; position: absolute; inset: 0; background: var(--hl, transparent); pointer-events: none; }
  .grid.points .gcell::before { border-radius: 50%; }
  .gcell > :global(*) { position: relative; }
  .gcell.cur { box-shadow: inset 0 0 0 2px var(--cursor-bg); }
  /* A target: a dot on an empty square, a ring round a piece it takes. */
  .gcell.target::after { content: ""; position: absolute; width: 30%; height: 30%; border-radius: 50%; background: rgb(0 0 0 / 0.3); pointer-events: none; }
  .gcell.target.occupied::after { width: 90%; height: 90%; box-sizing: border-box; background: none; border: calc(var(--cell) * 0.07) solid rgb(0 0 0 / 0.35); }
  .gcell.alert { color: var(--alert-fg); }
  /* A king in check: its picture takes no colour, so its square does, over any other tint. */
  .gcell.alert.occupied::before { background-image: linear-gradient(rgb(220 30 30 / 0.5), rgb(220 30 30 / 0.5)); }
  .glabel { display: flex; align-items: center; justify-content: center; color: var(--hidden-fg); font-size: 0.8em; padding: 0 0.3em; }
  .arrows { pointer-events: none; width: 100%; height: 100%; stroke: var(--accent-bg); stroke-width: 0.08; opacity: 0.8; }
  /* A colour the file's author drew (a PGN's [%csl] squares and [%cal] arrows), in the
     terminal boards' colours (boards.rs, tint_rgb): over the cell, or the arrow's own. */
  .gcell.tint-green { --hl: color-mix(in srgb, #15a01b 45%, transparent); }
  .gcell.tint-red { --hl: color-mix(in srgb, #dc1e1e 45%, transparent); }
  .gcell.tint-yellow { --hl: color-mix(in srgb, #f0b400 45%, transparent); }
  .gcell.tint-blue { --hl: color-mix(in srgb, #285adc 45%, transparent); }
  .gcell.hit { --hl: color-mix(in srgb, var(--search-hit-fg) 30%, transparent); }
  .gcell.last { --hl: rgb(246 224 90 / 0.45); }
  .gcell.selected { --hl: rgb(90 160 246 / 0.5); }
  .arrows .tint-green { stroke: #15a01b; }
  .arrows .tint-red { stroke: #dc1e1e; }
  .arrows .tint-yellow { stroke: #f0b400; }
  .arrows .tint-blue { stroke: #285adc; }
  .piece, .stone { font-size: 1.6em; line-height: 1; }
  .code { font-size: 0.85em; }
  .hit { background: color-mix(in srgb, var(--search-hit-fg) 30%, transparent); }
  .selected { font-weight: bold; }
  .alert { color: var(--alert-fg); }
  .pickable { cursor: pointer; }
  /* What the side to move can pick (a piece to move, one in hand to drop): a ring in the theme's
     accent, edged dark inside so it shows on any square. coxswain-core sends it only where it
     is meant to show (shogi, draughts, xiangqi). */
  .gcell.pickable::before { box-shadow: inset 0 0 0 calc(var(--cell) * 0.06) var(--accent-bg), inset 0 0 0 calc(var(--cell) * 0.09) rgb(0 0 0 / 0.35); }
  kbd { margin-left: 0.4em; font-size: 0.8em; opacity: 0.8; }
  .tabs[role="tablist"] { flex: 0; display: flex; gap: 0.3em; }
  .tabs .on { font-weight: bold; }
  .tabbody { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .split { flex: 1; display: flex; flex-direction: column; gap: 0.3em; min-height: 0; }
  .split.across { flex-direction: row; }
  /* A part keeps to its share: what it draws never covers the next part (#1358). What is higher
     than its share (a board in a low pane) is scrolled to (#1998). */
  .part { min-width: 0; min-height: 0; display: flex; flex-direction: column; overflow: auto; }
  .picture { flex: 1; min-height: 0; overflow: hidden; align-items: center; }
  img, iframe { max-width: 100%; }
  iframe { flex: 1; border: 0; }
  iframe.pdf { width: 100%; min-height: 60vh; }
  .font p { margin: 0.3em 0; overflow-wrap: anywhere; }
  /* Transparent parts of a picture on a checker, as the panels' previews show them. */
  img.natural { display: block; max-width: 100%; max-height: 60vh; }
  img.svg { background: #fff; border-radius: var(--r); padding: 8px; box-sizing: border-box; }
  img.loading { visibility: hidden; }
  .checker { background: repeating-conic-gradient(color-mix(in srgb, var(--border-fg) 50%, transparent) 0 25%, transparent 0 50%) 0 0 / 16px 16px; }
  .link { all: unset; cursor: pointer; text-decoration: underline; }
  .pick { all: unset; cursor: pointer; white-space: pre; }
  .pick:hover { text-decoration: underline; }
  .headwrap { overflow: hidden; flex: none; }
  .headline { overflow: visible; font-family: var(--mono-font); font-weight: bold; color: var(--hidden-fg); border-bottom: 1px solid var(--border-fg); }
  .r-heading, .r-strong { font-weight: bold; }
  .r-emphasis { font-style: italic; }
  .r-dim, .r-comment { color: var(--hidden-fg); }
  .r-link { color: var(--directory-fg); }
  .r-keyword { color: var(--directory-fg); font-weight: bold; }
  .r-string { color: var(--git-added-fg); }
  .r-number { color: var(--git-renamed-fg); }
  .r-code { font-family: var(--mono-font); }
  .r-added { color: var(--git-added-fg); }
  .r-removed { color: var(--git-deleted-fg); }
  .r-changed { color: var(--git-modified-fg); }
  .r-match, .r-hit { color: var(--search-hit-fg); font-weight: bold; }
  .r-warning { color: var(--git-modified-fg); }
  .r-error { color: var(--alert-fg); }
  /* highlight.js tokens, as Preview.svelte colours them (`view::TOKENS`). */
  .hljs :global(.hljs-keyword),
  .hljs :global(.hljs-selector-tag),
  .hljs :global(.hljs-built_in) { color: var(--symlink-fg); }
  .hljs :global(.hljs-string),
  .hljs :global(.hljs-attr) { color: var(--git-added-fg); }
  .hljs :global(.hljs-number),
  .hljs :global(.hljs-literal) { color: var(--search-hit-fg); }
  .hljs :global(.hljs-comment) { color: var(--hidden-fg); font-style: italic; }
  .hljs :global(.hljs-title),
  .hljs :global(.hljs-function) { color: var(--directory-fg); }
  .hljs :global(.hljs-type),
  .hljs :global(.hljs-class) { color: var(--git-modified-fg); }
  .hljs :global(.hljs-meta) { color: var(--git-renamed-fg); }
  .hljs :global(.hljs-addition) { color: var(--git-added-fg); background: color-mix(in srgb, var(--git-added-fg) 12%, transparent); }
  .hljs :global(.hljs-deletion) { color: var(--git-deleted-fg); background: color-mix(in srgb, var(--git-deleted-fg) 12%, transparent); }
</style>
