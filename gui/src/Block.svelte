<script>
  // One block of a preview's view (Blocks.svelte): drawn by its type, its large parts fetched
  // only where they are on screen (Rows.svelte draws only those), its keys from coxswain-core.
  // Containers draw their children with this component again. Every text is drawn as text.
  import { tick, untrack, onDestroy } from "svelte";
  import Rows from "./Rows.svelte";
  import Block from "./Block.svelte";
  import { t } from "./i18n.svelte.js";
  import { keyString, convertFileSrc } from "./lib.js";
  import { loadFont } from "./renderers.js";
  import { CHUNK, chunksFor, keyAct, tintClass, nextSort, symbol, markClasses, countText, treeList, rowOf, hexLines, unbase64, htmlLines, PICKABLE, userRange, keepNear, dropTiles } from "./blocks.js";
  import { hljs } from "./hl.js";
  import { load } from "./grammars.js";

  /** `depth`: how deep in containers and pages; past `MAX_DEPTH` nothing more is drawn. */
  let { view, index, ctx, depth = 0 } = $props();
  const MAX_DEPTH = 16;

  const b = $derived(depth > MAX_DEPTH ? null : view.blocks[index]);
  const ROW = 20;
  /** Parts a column gives the height they need. */
  const SHORT = ["buttons", "choice", "note"];
  /** Bumped when a fetch lands: what is drawn from the store is drawn again. */
  let version = $state(0);
  /** What was fetched for this block at this revision (Blocks.svelte keeps it while it lasts). */
  const st = $derived(b ? ctx.store(b.id, b.revision) : null);
  let cursor = $state(0);
  let cell = $state([0, 0]);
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
  });
  // A tab the user chose stays until the view shows another one.
  let lastShown;
  $effect(() => {
    if (b?.shown !== lastShown) {
      lastShown = b?.shown;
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

  function fetchRange(first, last) {
    const s = st;
    const redraw = fresh(first, last);
    for (const [a, z] of chunksFor(first, last, b.count?.n ?? 0, s.asked)) {
      s.asked.set(a, z);
      const table = b.type === "table";
      ctx.fetch(b.id, b.revision, table ? { rows: [a, z] } : { lines: [a, z] }, redraw).then((r) => {
        // A line's own number (a file's line under a filter), when the session gives them.
        if (!table && r?.numbers?.length) {
          s.numbers ??= new Map();
          r.numbers.forEach((n, j) => s.numbers.set(a + j, n));
          s.widest = Math.max(s.widest ?? 0, ...r.numbers);
        }
        land(s, r, a, (r) => (table ? r.rows : r.lines) ?? []);
        if (!table && b.language && r?.lines) colour(s, a, r.lines, b.language);
      });
    }
  }

  /** The numbers' width: the widest number the block has shown, so the header and every line
   *  start at the same place. */
  const noW = $derived((version, `${Math.max(4, String(Math.max(b?.count?.n ?? 0, st?.widest ?? 0)).length)}ch`));
  /** How far the lines are scrolled sideways: the header goes with them. */
  let headLeft = $state(0);
  $effect(() => {
    const box = b?.header ? el?.querySelector(".lines") : null;
    headLeft = box?.scrollLeft ?? 0;
    if (!box) return;
    const on = () => (headLeft = box.scrollLeft);
    box.addEventListener("scroll", on);
    return () => box.removeEventListener("scroll", on);
  });

  /** A text block's lines in its language, by highlight.js (its grammar loaded the first time):
   *  each chunk on its own, so a comment opened above the chunk is not known in it. Lines a
   *  session gave roles of its own (a log's levels) keep them. */
  async function colour(s, from, lines, lang) {
    if (lines.some((l) => l.some((x) => x.r !== "plain" || x.l !== undefined))) return;
    await load(lang).catch(() => {});
    if (!hljs.getLanguage(lang) || s.dropped) return;
    const html = htmlLines(hljs.highlight(lines.map((l) => l.map((x) => x.t).join("")).join("\n"), { language: lang, ignoreIllegals: true }).value);
    html.forEach((h, i) => s.items.set(from + i, Object.assign([...(s.items.get(from + i) ?? [])], { html: h })));
    version++;
  }

  function fetchBytes(first, last) {
    const s = st;
    const { start, end } = b;
    for (const [a, z] of chunksFor(first, last, Math.ceil((end - start) / 16), s.asked)) {
      s.asked.set(a, z);
      ctx.fetch(b.id, b.revision, { bytes: [start + a * 16, Math.min(end, start + z * 16)] }).then((r) => r && land(s, r, a, (r) => hexLines(unbase64(r.bytes), r.start)));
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

  // The cursor rests on a row of a tree or table: the session hears it (its details follow).
  let pointWait;
  let pointed = "";
  /** The user moved this block's cursor (a key, a click): only then is the session told. */
  let moved = false;
  $effect(() => {
    const i = cursor;
    if (!view.follow || (b?.type !== "tree" && b?.type !== "table") || !untrack(() => moved)) return;
    clearTimeout(pointWait);
    const tell = (tries) => {
      const target = b.type === "table" ? { row: i } : tree?.at(i)?.node ? { node: tree.at(i).node.id } : null;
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
  const rows = $derived.by(() => {
    const s = st;
    if (!s) return { length: 0, slice: () => [] };
    // One list per store, reading the block as it is now: a new view (a tick) is no new list.
    return (s.rows ??= {
      listed: 0,
      get length() {
        version;
        return count();
      },
      slice(a, z) {
        version;
        const n = count();
        return Array.from({ length: Math.max(0, Math.min(z, n) - a) }, (_, j) => (tree ? { path: a + j, ...tree.at(a + j) } : { path: a + j, v: s.items.get(a + j) }));
      },
    });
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
    const act = keyAct(b.type, k);
    if (!act || act.focus || e.target !== el) return;
    moved = true;
    revealTo = null;
    const n = rows.length;
    const screen = Math.max(1, Math.floor(height / ROW) - 1);
    const to = (i) => (cursor = Math.max(0, Math.min(n - 1, i)));
    if (n === 0 && (act.move || act.screen || act.ends !== undefined || act === "pick") && b.type !== "grid") return;
    if (act.step) step(act.step);
    else if (act.tab) tab = Math.max(0, Math.min(b.labels.length - 1, shownTab + act.tab));
    else if (b.type === "grid" && act.move) cell = [Math.max(0, Math.min(b.columns - 1, cell[0] + act.move[0])), Math.max(0, Math.min(b.rows - 1, cell[1] + act.move[1]))];
    else if (b.type === "grid" && act === "pick") ctx.pick(b.id, { cell }, el.querySelector(".cur"));
    else if (act.move) to(cursor + act.move[1]);
    else if (act.screen) to(cursor + act.screen * screen);
    else if (act.ends !== undefined) to(act.ends ? n - 1 : 0);
    else if (act.open !== undefined && tree) {
      // → opens the node; ← closes it, or goes to its parent.
      const at = tree.at(cursor);
      if (act.open || st.open.has(at.node?.id)) toggle(at.node, act.open);
      else if (at.parent !== null) for (let i = cursor - 1; i >= 0; i--) if (tree.at(i).node?.id === at.parent) return void (to(i), e.preventDefault(), e.stopPropagation());
    } else if (act === "sort" && b.columns.length) {
      const [c, d] = nextSort(b.sorted, b.columns.length);
      ctx.send({ sort: [b.id, c, d] });
    } else if (act === "filter") {
      filtering = true;
      tick().then(() => el.querySelector(".filter")?.focus());
    } else if (act.hit) hit(act.hit);
    else if (act === "pick" && (b.type === "table" || b.type === "text" || b.type === "tree")) pickRow(cursor, { currentTarget: el.querySelector(".cursor") });
    else if (act === "pick" && (b.type === "timeline" || b.type === "pager")) ctx.pick(b.id, { item: b.current }, el);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** N and Shift+N: the next or the previous row or line that matches the query. */
  function hit(by) {
    const go = (hits) => {
      const next = by > 0 ? hits.find((h) => h > cursor) : hits.findLast((h) => h < cursor);
      if (next === undefined) ctx.say(t("preview.no_more_hits"));
      else cursor = next;
    };
    if (st.hits) return go(st.hits);
    ctx.fetch(b.id, b.revision, { hits: [0, 10_000] }).then((r) => r?.hits && go((st.hits = r.hits)));
  }

  // A button with a prompt: its line, typed in the block.
  let prompting = $state(null);
  let typed = $state("");
  let filter = $state("");
  /** The filter box: always for a table with a query, after / for the others. */
  let filtering = $state(false);
  let filterWait;
  function query(v) {
    clearTimeout(filterWait);
    filterWait = setTimeout(() => ctx.send({ query: [b.id, v] }), 250);
  }
  /** Enter or Esc in the filter box: the keys back to the block (Esc also closes the box). */
  function filterKey(ev) {
    if (ev.key !== "Enter" && ev.key !== "Escape") return;
    ev.preventDefault();
    ev.stopPropagation();
    if (ev.key === "Escape" && !b.query) {
      // The box goes, and its filter with it: no filter stays on unseen.
      filtering = false;
      if (filter) query((filter = ""));
    }
    el.focus();
  }
  const takesKeys = $derived(["text", "bytes", "table", "tree", "grid", "pager", "timeline", "tabs"].includes(b?.type) || (b?.type === "picture" && b?.regions.length > 0));
  const shownTab = $derived(tab >= 0 && tab < (b?.children?.length ?? 0) ? tab : (b?.shown ?? 0));
  /** A grid's cells start past its labels: every item is placed, so the arrows can lie over them. */
  const gx = $derived(b?.row_labels?.length ? 1 : 0);
  const gy = $derived(b?.column_labels?.length ? 1 : 0);
  // A picture fits the room it has, both ways (#1358).
  const scale = $derived(b?.type === "picture" && b?.width ? Math.min(1, (width || b?.width) / b?.width, b?.height ? (height || b.height) / b.height : 1) : 1);
</script>

<!-- A text line: a span the session marks pickable (a log's column value, a fold's marker) is a
     button that picks it. -->
{#snippet textSpans(line, row)}
  {#each line ?? [] as s, k (k)}{#if s.l !== undefined}<button class="link r-{s.r}" title={s.l} onclick={() => ctx.follow(s.l)}>{s.t}</button>{:else if (version, st.marks.get(tkey({ span: [row, k] })) ?? 0) & PICKABLE}<button class="pick r-{s.r}" onclick={(ev) => (ev.stopPropagation(), (cursor = row), ctx.pick(b.id, { span: [row, k] }, ev.currentTarget))}>{s.t}</button>{:else}<span class="r-{s.r}">{s.t}</span>{/if}{/each}
{/snippet}

{#snippet spans(line)}
  {#each line ?? [] as s, i (i)}{#if s.l !== undefined}<button class="link r-{s.r}" title={s.l} onclick={() => ctx.follow(s.l)}>{s.t}</button>{:else}<span class="r-{s.r}">{s.t}</span>{/if}{/each}
{/snippet}

{#if b}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
  <div class="blk {b.type}" data-index={index} data-type={b.type} tabindex={takesKeys ? 0 : undefined} bind:this={el} bind:clientWidth={width} bind:clientHeight={height} onkeydown={keydown}>
    {#if b.type === "note"}
      {#each b.lines as line, i (i)}<p>{@render spans(line)}</p>{/each}
    {:else if b.type === "fields"}
      <dl>{#each b.pairs as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>
    {:else if b.type === "text" || b.type === "bytes"}
      {#if filtering}<input class="filter" placeholder={t("preview.filter")} bind:value={filter} oninput={() => query(filter)} onkeydown={filterKey} spellcheck="false" />{/if}
      <!-- The header (a log's column names), above the lines and scrolled sideways with them. -->
      {#if b.header}<div class="headwrap"><div class="line headline" style:transform="translateX(-{headLeft}px)"><span class="no" style:min-width={noW}></span><span>{b.header}</span></div></div>{/if}
      <Rows class="lines" items={rows} rowH={ROW} {cursor} onrange={b.type === "text" ? fetchRange : fetchBytes}>
        {#snippet row(e, i)}
          <div class="line {marked({ row: i })}" class:cursor={i === cursor} role="presentation" onclick={() => ((moved = true), (cursor = i))} ondblclick={(ev) => b.type === "text" && pickRow(i, ev)}>
            {#if b.type === "bytes"}
              {#if e.v}<span class="no">{e.v[0]}</span> <span>{e.v[1]}</span> <span class="r-dim">{e.v[2]}</span>{/if}
            {:else}
              <!-- highlight.js's HTML: it escapes the text, so nothing in the file is read as HTML. -->
              <span class="no" style:min-width={noW}>{(version, st.numbers?.get(i)) ?? i + 1}</span>{#if e.v?.html !== undefined}<span class="hljs">{@html e.v.html}</span>{:else if e.v}{@render textSpans(e.v, i)}{/if}
            {/if}
          </div>
        {/snippet}
      </Rows>
      {#if b.count && !b.count.exact}<p class="more">{t("preview.at_least", { count: countText(b.count).slice(0, -1) })}</p>{/if}
    {:else if b.type === "table" || b.type === "tree"}
      {#if b.query || filtering}<input class="filter" placeholder={t("preview.filter")} bind:value={filter} oninput={() => query(filter)} onkeydown={filterKey} spellcheck="false" />{/if}
      <div class="head" role="row">
        {#if b.type === "tree"}<span class="label"></span>{/if}
        {#each b.columns as c, j (j)}
          {@const on = b.sorted?.[0] === j}
          <button class="col" role="columnheader" aria-sort={on ? (b.sorted[1] ? "descending" : "ascending") : "none"} onclick={() => ctx.send({ sort: [b.id, j, on ? !b.sorted[1] : false] })}>{c}{#if on}{b.sorted[1] ? " ▼" : " ▲"}{/if}</button>
        {/each}
      </div>
      <Rows class="lines" items={rows} rowH={ROW} {cursor} onrange={b.type === "tree" ? fetchTree : fetchRange}>
        {#snippet row(e, i)}
          <!-- The block's own keys move the cursor and pick (Enter): a row takes no keys itself. -->
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
          <div class="line trow {b.type === 'tree' && e.node ? marked({ node: e.node.id }) : marked({ row: i })}" class:cursor={i === cursor} role="row" onclick={() => ((moved = true), (revealTo = null), (cursor = i))} ondblclick={(ev) => pickRow(i, ev)}>
            {#if b.type === "tree"}
              <span class="label" style:padding-left="{Math.min(e.depth, 32)}em">
                {#if e.node?.count.n}<button class="fold" aria-expanded={st.open.has(e.node.id)} onclick={(ev) => (ev.stopPropagation(), toggle(e.node))}>{st.open.has(e.node.id) ? "▾" : "▸"}</button>{:else}<span class="fold"></span>{/if}
                {#if e.node}{@render spans(e.node.label)}{/if}
              </span>
              {#each b.columns as _, j (j)}<span class="cell">{e.node?.cells[j] ?? ""}</span>{/each}
            {:else}
              {#each b.columns as _, j (j)}<span class="cell">{#if e.v}{@render spans(e.v[j])}{/if}</span>{/each}
            {/if}
          </div>
        {/snippet}
      </Rows>
    {:else if b.type === "picture"}
      {@const src = (version, b.source?.tiles !== undefined || st.broken ? null : st.url)}
      <!-- A picture of a file whose size is not known here (an SVG): as large as it is, within the pane. -->
      <!-- A file shown by its path keeps its own size and turn (a phone photo's orientation), within the pane. -->
      {@const natural = !!b.source?.path}
      <div class="pic checker" style:width={b.width && !natural ? `${b.width * scale}px` : null} style:height={b.height && !natural ? `${b.height * scale}px` : null}>
        {#if src}
          <img src={src} alt={b.alt} class:natural style:width={b.width && !natural ? "100%" : null} style:height={b.width && !natural ? "100%" : null} onerror={() => ((st.broken = true), version++)} />
        {:else if b.source?.tiles !== undefined}
          {#each tiles as tl (tl.key)}
            {@const url = (version, st.items.get(`tile ${tl.key}`))}
            {@const px = tl.side * 2 ** tl.level * scale}
            {#if url}<img class="tile" src={url} alt="" style:left="{tl.c * px}px" style:top="{tl.r * px}px" style:width="{px}px" />{/if}
          {/each}
        {:else}
          <p class="more">{b.alt}</p>
        {/if}
        {#each b.regions as [x, y, w, h, tip], i (i)}
          <button class="region {marked({ region: i })}" title={tip} aria-label={tip} style:left="{x * scale}px" style:top="{y * scale}px" style:width="{w * scale}px" style:height="{h * scale}px" onclick={(ev) => ctx.pick(b.id, { region: i }, ev.currentTarget)}></button>
        {/each}
      </div>
    {:else if b.type === "pager" || b.type === "timeline"}
      <div class="steps">
        <button title="Home" onclick={() => step("first")}>⏮</button>
        <button title="←" onclick={() => step({ by: -1 })}>◀</button>
        <span>{t(b.type === "pager" ? "preview.page_of" : "preview.step", { n: b.current + 1, count: countText(b.count) })}</span>
        <button title="→" onclick={() => step({ by: 1 })}>▶</button>
        <button title="End" onclick={() => step("last")}>⏭</button>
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
      <div class="grid" class:points={b.points} style:grid-template-columns="{b.row_labels.length ? 'auto ' : ''}repeat({b.columns}, 2.4em)">
        {#if b.column_labels.length}
          {#each b.column_labels as l, j (j)}<span class="glabel" style:grid-row="1" style:grid-column={j + 1 + gx}>{l}</span>{/each}
        {/if}
        {#each Array.from({ length: b.rows }) as _, r (r)}
          {#if b.row_labels.length}<span class="glabel" style:grid-row={r + 1 + gy} style:grid-column="1">{b.row_labels[r]}</span>{/if}
          {#each Array.from({ length: b.columns }) as _, c (c)}
            {@const x = b.cells[r * b.columns + c]}
            {@const s = symbol(x?.[0])}
            <button class="gcell {markClasses(x?.[1] ?? 0)} {tintClass(x?.[2])}" style:grid-row={r + 1 + gy} style:grid-column={c + 1 + gx} class:dark={!b.points && (r + c) % 2 === 1} class:cur={cell[0] === c && cell[1] === r} tabindex="-1" aria-label={x?.[0] ?? ""} onclick={(ev) => (el.focus(), (cell = [c, r]), ctx.pick(b.id, { cell: [c, r] }, ev.currentTarget))}><span class={s.cls}>{s.text}</span></button>
          {/each}
        {/each}
        {#if b.arrows.length}
          <!-- Over the cells: placed in the grid's own tracks, past the labels. -->
          <svg class="arrows" viewBox="0 0 {b.columns} {b.rows}" preserveAspectRatio="none" aria-hidden="true"
            style:grid-column="{1 + gx} / span {b.columns}" style:grid-row="{1 + gy} / span {b.rows}">
            {#each b.arrows as [c0, r0, c1, r1, tint], i (i)}<line class={tintClass(tint)} x1={c0 + 0.5} y1={r0 + 0.5} x2={c1 + 0.5} y2={r1 + 0.5} />{/each}
          </svg>
        {/if}
      </div>
    {:else if b.type === "buttons"}
      <div class="buttons">
        {#each b.buttons as x, i (i)}
          {#if prompting === x.id}
            <!-- svelte-ignore a11y_autofocus -->
            <input autofocus placeholder={x.prompt} aria-label={x.prompt} bind:value={typed}
              onkeydown={(ev) => {
                if (ev.key === "Enter") ((prompting = null), ctx.send({ press: [x.id, typed] }));
                else if (ev.key === "Escape") prompting = null;
                else return;
                ev.preventDefault();
                ev.stopPropagation();
              }} />
          {:else}
            <button data-button={x.id} disabled={!x.enabled} title={x.tip || x.prompt || x.label} onclick={() => (x.prompt ? ((prompting = x.id), (typed = "")) : ctx.send({ press: [x.id, null] }))}>{x.label}{#if x.key}<kbd>{x.key}</kbd>{/if}</button>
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
      {#if !url}<p class="more">{b.alt || t("preview.reading")}</p>
      {:else if b.mime.startsWith("image/")}<img src={url} alt={b.alt} />
      {:else if b.mime.startsWith("audio/")}<audio src={url} controls aria-label={b.alt}></audio>
      {:else if b.mime.startsWith("video/")}<!-- svelte-ignore a11y_media_has_caption --><video src={url} controls aria-label={b.alt}></video>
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
        {#each b.labels as l, i (i)}<button role="tab" class:on={i === shownTab} aria-selected={i === shownTab} onclick={() => (tab = i)}>{l}</button>{/each}
      </div>
      {#if b.children[shownTab] !== undefined}<div class="tabbody">{#key b.children[shownTab]}<Block {view} index={b.children[shownTab]} {ctx} depth={depth + 1} />{/key}</div>{/if}
    {:else if b.type === "split"}
      <div class="split" class:across={b.across}>
        <!-- Short parts (buttons, a choice, a note) take the height they need in a column, so
             buttons that wrap never cover the part below (#1358), as does a share of 0 (a row of
             buttons); the rest share what is left. -->
        {#each b.children as c, i (c)}<div class="part" style:flex={b.shares[i] === 0 || (!b.across && SHORT.includes(view.blocks[c]?.type)) ? "0 0 auto" : `${b.shares[i] ?? 1} 1 0`}><Block {view} index={c} {ctx} depth={depth + 1} /></div>{/each}
      </div>
    {:else if b.type === "web"}
      <!-- The sealed web view (#1348) mounts here, given as `web` to Blocks.svelte. -->
      {#if ctx.web}{@render ctx.web(b)}{:else}<div class="web-hook" data-entry={b.entry}></div>{/if}
    {/if}
  </div>
{/if}

<style>
  .blk { min-height: 0; display: flex; flex-direction: column; outline: none; position: relative; }
  .blk:focus-visible { box-shadow: inset 0 0 0 1px var(--accent-bg); }
  .text, .bytes, .table, .tree, .timeline, .tabs, .split, .pager { flex: 1; }
  p { margin: 0.2em 0; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 0 0.8em; margin: 0; }
  dt { color: var(--hidden-fg); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .blk :global(.lines) { flex: 1; overflow: auto; font-family: var(--mono-font); min-height: 4em; }
  .line { height: 20px; line-height: 20px; white-space: pre; overflow: hidden; display: flex; gap: 0.6em; }
  .line.cursor { background: var(--cursor-bg); color: var(--cursor-fg); }
  .no { color: var(--hidden-fg); min-width: 4ch; text-align: right; user-select: none; }
  .head { display: flex; gap: 0.6em; border-bottom: 1px solid var(--border-fg); }
  .col { all: unset; cursor: pointer; flex: 1; font-weight: bold; }
  .cell, .label { flex: 1 1 0; min-width: 0; box-sizing: border-box; overflow: hidden; text-overflow: ellipsis; }
  .fold { all: unset; display: inline-block; width: 1.2em; cursor: pointer; }
  .filter { margin-bottom: 0.3em; }
  .more { color: var(--hidden-fg); font-style: italic; }
  .pic { position: relative; max-width: 100%; }
  .tile { position: absolute; }
  .region { all: unset; position: absolute; cursor: pointer; }
  .region:hover, .region:focus-visible, .region.selected { outline: 2px solid var(--accent-bg); }
  .steps, .buttons { display: flex; gap: 0.4em; align-items: center; flex-wrap: wrap; }
  .page { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: auto; }
  .grid { display: grid; width: max-content; border: 1px solid var(--border-fg); }
  .gcell { all: unset; width: 2.4em; height: 2.4em; display: flex; align-items: center; justify-content: center; cursor: pointer; }
  .gcell.dark { background: color-mix(in srgb, currentColor 15%, transparent); }
  .grid.points .gcell { background: linear-gradient(currentColor, currentColor) center / 1px 100% no-repeat, linear-gradient(currentColor, currentColor) center / 100% 1px no-repeat; }
  .gcell.cur { box-shadow: inset 0 0 0 2px var(--cursor-bg); }
  .gcell.selected { background: var(--accent-bg); color: var(--accent-fg); }
  .gcell.target::after { content: "•"; position: absolute; opacity: 0.6; }
  .gcell.last { box-shadow: inset 0 0 0 2px var(--git-modified-fg); }
  .gcell.alert { color: var(--st-red); }
  .glabel { display: flex; align-items: center; justify-content: center; color: var(--hidden-fg); font-size: 0.8em; padding: 0 0.3em; }
  .arrows { pointer-events: none; width: 100%; height: 100%; stroke: var(--accent-bg); stroke-width: 0.08; opacity: 0.8; }
  /* A colour the file's author drew (a PGN's [%csl] squares and [%cal] arrows), in the theme's
     colours: under the cell, or the arrow's own. */
  .gcell.tint-green { background: color-mix(in srgb, var(--git-added-fg) 45%, transparent); }
  .gcell.tint-red { background: color-mix(in srgb, var(--st-red) 45%, transparent); }
  .gcell.tint-yellow { background: color-mix(in srgb, var(--st-yellow) 45%, transparent); }
  .gcell.tint-blue { background: color-mix(in srgb, var(--directory-fg) 45%, transparent); }
  .arrows .tint-green { stroke: var(--git-added-fg); }
  .arrows .tint-red { stroke: var(--st-red); }
  .arrows .tint-yellow { stroke: var(--st-yellow); }
  .arrows .tint-blue { stroke: var(--directory-fg); }
  .piece, .stone { font-size: 1.6em; line-height: 1; }
  .code { font-size: 0.85em; }
  .hit { background: color-mix(in srgb, var(--search-hit-fg) 30%, transparent); }
  .selected { font-weight: bold; }
  .alert { color: var(--st-red); }
  .pickable { cursor: pointer; }
  kbd { margin-left: 0.4em; font-size: 0.8em; opacity: 0.8; }
  .tabs[role="tablist"] { flex: 0; display: flex; gap: 0.3em; }
  .tabs .on { font-weight: bold; }
  .tabbody { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .split { flex: 1; display: flex; flex-direction: column; gap: 0.3em; min-height: 0; }
  .split.across { flex-direction: row; }
  /* A part keeps to its share: what it draws never covers the next part (#1358). */
  .part { min-width: 0; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
  .picture { flex: 1; min-height: 0; overflow: hidden; }
  img, video, iframe { max-width: 100%; }
  iframe { flex: 1; border: 0; }
  iframe.pdf { width: 100%; min-height: 60vh; }
  .font p { margin: 0.3em 0; overflow-wrap: anywhere; }
  /* Transparent parts of a picture on a checker, as the panels' previews show them. */
  img.natural { display: block; max-width: 100%; max-height: 60vh; }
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
  .r-match { color: var(--search-hit-fg); font-weight: bold; }
  .r-warning { color: var(--git-modified-fg); }
  .r-error { color: var(--git-deleted-fg); }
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
