<script>
  import { ui, sortTab, mark, openItem, pickDim, toggleMark, dragOut, columnMenu, rowContext, rowMenu, gitFacts, cmpGlyph, cmpClass, cmpLabel } from "./app.svelte.js";
  import { size, date, day, age, ageStyle, TAG_COLORS, tagName, basename, invoke } from "./lib.js";
  import { t as tr, num } from "./i18n.svelte.js"; // `t` is the tab here
  import Rows from "./Rows.svelte";

  /** @type {{ t: any, active: boolean, onfocus: Function }} */
  let { t, active, onfocus } = $props();
  let root = $state();
  let width = $state(1000);

  $effect(() => {
    if (!root) return;
    const ro = new ResizeObserver(() => (width = root.clientWidth));
    ro.observe(root);
    return () => ro.disconnect();
  });

  // Chosen columns, minus the ones a narrow pane has no room for. Modified shrinks to its age
  // chip before anything else goes.
  const COLS = [
    // rem, not em: the header's smaller font must not make its columns narrower than the rows'.
    { id: "type", w: "6rem", min: 620 },
    { id: "size", w: "6.5rem", min: 340 },
    { id: "files", w: "5rem", min: 620 },
    { id: "modified", w: "13rem", narrow: "3.2rem" },
    // The last commit: in a repository (or a history), when switched on in Settings.
    { id: "commit", w: "12rem", min: 620 },
    { id: "created", w: "6.5rem", min: 620 },
  ];
  const has = (id) => id !== "commit" || (ui.cfg.settings.git_last_commit && !!t.last);
  const shown = $derived(new Set(COLS.filter((c) => ui.columns[c.id] && width >= (c.min ?? 0) && has(c.id)).map((c) => c.id)));
  const template = $derived(
    ["minmax(0, 1fr)", ...COLS.filter((c) => shown.has(c.id)).map((c) => (c.narrow && width < 620 ? c.narrow : c.w))].join(" "),
  );

  const chip = (m) => (ui.cfg.gui.age_colours ? ageStyle(m, ui.cfg.themes[ui.theme]) : "");

  /** Every row is this high (`--row`, set by applyTheme from the same two settings). */
  const rowH = $derived(Math.round(ui.cfg.gui.font_size * ui.cfg.gui.line_height));

  // A history's list of commits: the graph's rows for the window in view (by commit id), which
  // core works out only as far down as asked. Asked again each 16 rows scrolled.
  const commits = $derived(!!t.history && !t.history.commit && t.history.view === "history");
  const win = $derived(Math.floor(t.top / rowH / 16) * 16);
  let graph = $state({});
  /** The newest window asked for: a reply to an older one, come late, is dropped. */
  let asked = 0;
  $effect(() => {
    // A reply still on its way is dropped too.
    if (!commits) return void (++asked, (graph = {}));
    // Asked again when the list is read again (its graph is new then).
    t.items.listed;
    const [dir, from, mine] = [t.dir, Math.max(0, win - 16), ++asked];
    // 160 rows: a tall screenful and the margin around it.
    invoke("history_graph", { dir, from, to: from + 160 })
      .then((rows) => {
        if (mine !== asked || dir !== t.dir) return;
        graph = Object.fromEntries(rows.map((r) => [r.id, r]));
      })
      // No lanes then, rather than another window's.
      .catch(() => mine === asked && (graph = {}));
  });
  /** Lanes as wide as the widest row in view, at most 12. */
  const lanes = $derived(Math.min(12, Math.max(0, ...Object.values(graph).map((r) => Math.max(r.node, ...r.up.flat(), ...r.down.flat()) + 1))));
  const LANE = 12;
  const x = (c) => c * LANE + LANE / 2;
  const laneColour = (c) => `var(--lane-${c % 6})`;

  const g = $derived(ui.cfg.glyphs);
  const gitGlyph = (kind) =>
    ({ modified: g.modified, added: g.staged, untracked: g.untracked, deleted: g.deleted, renamed: g.renamed, conflict: g.conflict, ignored: g.ignored })[kind] ?? "";

  /** The git status for a tooltip: "modified", or "modified (staged)". */
  const gitTip = (st) => {
    const k = tr(`details.git.${st.kind}`);
    return st.staged ? tr("details.git_staged", { kind: k }) : k;
  };

  function kind(e) {
    if (e.is_dir) return "directory";
    if (e.is_symlink) return "symlink";
    if (e.is_exec) return "executable";
    return "";
  }

  const ext = (e) => (!e.is_dir && e.name.lastIndexOf(".") > 0 ? e.name.slice(e.name.lastIndexOf(".") + 1) : "");

  async function sortBy(k) {
    onfocus();
    t.reverse = t.sort === k && !t.reverse;
    t.sort = k;
    sortTab(t);
  }
  const arrow = (k) => (t.sort === k ? (t.reverse ? "\u{f0de}" : "\u{f0dd}") : "");

  function click(ev, i) {
    onfocus();
    if (ev.shiftKey) mark(t, { range: [Math.min(t.cursor, i), Math.max(t.cursor, i)] });
    t.cursor = i;
    if (ev.ctrlKey || ev.metaKey) toggleMark(t, i);
  }
</script>

<div class="details" bind:this={root} style:--cols={template} class:narrow={width < 620}>
  <div
    class="cols head"
    role="row"
    tabindex="-1"
    title={tr("details.head_tip")}
    oncontextmenu={(ev) => {
      ev.preventDefault();
      columnMenu();
    }}
  >
    <button onclick={() => sortBy("name")}>{tr("details.col.name")} <i>{arrow("name")}</i></button>
    {#if shown.has("type")}<button onclick={() => sortBy("ext")}>{tr("details.col.type")} <i>{arrow("ext")}</i></button>{/if}
    {#if shown.has("size")}<button class="r" onclick={() => sortBy("size")}>{tr("details.col.size")} <i>{arrow("size")}</i></button>{/if}
    {#if shown.has("files")}<span class="r" title={tr("details.files_tip")}>{tr("details.col.files")}</span>{/if}
    {#if shown.has("modified")}<button onclick={() => sortBy("time")}>{tr(t.bin ? "bin.col_deleted" : "details.col.modified")} <i>{arrow("time")}</i></button>{/if}
    {#if shown.has("commit")}<button onclick={() => sortBy("commit")} title={tr("details.commit_tip")}>{tr("details.col.commit")} <i>{arrow("commit")}</i></button>{/if}
    {#if shown.has("created")}<span>{tr("details.col.created")}</span>{/if}
  </div>
  <Rows class="rows" items={t.items} {rowH} cursor={t.cursor} bind:top={t.top} role="listbox" tabindex="-1" aria-label={t.dir}>
    {#snippet row(e, i)}
      {#if e.placeholder}
        <div role="option" tabindex="-1" aria-selected={i === t.cursor} class="cols row" class:cursor={i === t.cursor} class:focused={active}></div>
      {:else}
      {@const st = e.name === ".." ? undefined : (t.git?.files[e.name] ?? t.git?.all)}
      {@const marked = !!e.m}
      {@const gr = commits ? graph[basename(e.path)] : undefined}
      <!-- Keyboard handling is global (App.svelte); rows are pointer targets. -->
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <div
        role="option"
        tabindex="-1"
        aria-selected={i === t.cursor}
        class="cols row {kind(e)}"
        class:hidden={e.hidden}
        class:dimmed={pickDim(e)}
        class:marked
        class:cursor={i === t.cursor}
        class:focused={active}
        data-drop={e.is_dir && e.name !== ".." ? e.path : undefined}
        class:drop={e.is_dir && ui.dropDir === e.path}
        draggable={e.name !== ".."}
        ondragstart={(ev) => {
          ev.preventDefault();
          dragOut(t, i);
        }}
        onclick={(ev) => click(ev, i)}
        ondblclick={() => openItem(t, i)}
        oncontextmenu={(ev) => rowContext(ev, t, i, onfocus)}
        title={ui.facts[e.path]?.join("\n")}
        onmouseenter={e.is_dir ? () => gitFacts(e.path) : undefined}
      >
        <span class="name">
          {#if gr}
            <!-- Its lane, the lines from its children above and to its parents below. -->
            <svg class="graph" width={lanes * LANE} height={rowH} aria-hidden="true">
              {#each gr.up.filter(([a]) => a < lanes) as [a, b]}
                <path d="M{x(a)} 0 C{x(a)} {rowH / 4} {x(b)} {rowH / 4} {x(b)} {rowH / 2}" stroke={laneColour(a)} />
              {/each}
              {#each gr.down.filter(([, c]) => c < lanes) as [b, c]}
                <path d="M{x(b)} {rowH / 2} C{x(b)} {(rowH * 3) / 4} {x(c)} {(rowH * 3) / 4} {x(c)} {rowH}" stroke={laneColour(c)} />
              {/each}
              {#if gr.node < lanes}<circle cx={x(gr.node)} cy={rowH / 2} r="3.5" fill={laneColour(gr.node)} />{/if}
            </svg>
            {#if gr.side}<span class="side side-{gr.side}" title={tr(`history.side_${gr.side}`)}>{gr.side === "ahead" ? g.ahead : g.behind}</span>{/if}
            {#each gr.refs ?? [] as r (r)}<span class="ref" class:head={r.startsWith("HEAD")}>{r}</span>{/each}
          {:else}
          <span class="icon" style:color={e.icon.color || null}>{e.name === ".." ? "\u{f062}" : e.icon.glyph}</span>
          {/if}
          <!-- In a model store: the model it is, then its hashed name (`local_models::names`). -->
          <span class="label" dir="auto">{#if t.models?.[e.name]}{t.models[e.name]} <span class="hash">{e.name}</span>{:else}{e.name}{/if}{#if e.origin}&ensp;<span class="hash" title={tr("bin.from", { folder: e.origin })}>{e.origin}</span>{/if}</span>
          {#if e.tag}<span class="tag" style:background={TAG_COLORS[e.tag]} title={tagName(e.tag)}></span>{/if}
          {#if st}<span class="git git-{st.kind}" title={gitTip(st)}>{gitGlyph(st.kind)}</span>{/if}
          {#if e.name !== ".." && t.cmp?.[e.name]}<span class="cmp cmp-{cmpClass(t, t.cmp[e.name])}" title={cmpLabel(t.cmp[e.name])}>{cmpGlyph(t, t.cmp[e.name])}</span>{/if}
          {#if e.online}<span class="cloud" title={tr("details.online")}>{g.cloud}</span>{/if}
          <!-- The action menu on this row, shown on the row under the mouse and the cursor's. -->
          {#if e.name !== ".."}<button class="more" tabindex="-1" title="{tr('action.action_menu')} ({ui.cfg.actions.action_menu?.[1] ?? ''})" aria-label={tr("action.action_menu")} onclick={(ev) => rowMenu(ev, t, i, onfocus)} ondblclick={(ev) => ev.stopPropagation()}>⋯</button>{/if}
        </span>
        {#if shown.has("type")}<span class="ext">{e.referenced ? tr("zfs.referenced", { size: size(e.referenced) }) : e.is_dir ? (e.name === ".." ? "" : tr("details.folder")) : ext(e)}</span>{/if}
        {#if shown.has("size")}
          <span class="size">
            {#if e.is_dir}{t.sizes[e.path] !== undefined ? size(t.sizes[e.path]) : ""}{:else}{size(e.size)}{/if}
          </span>
        {/if}
        {#if shown.has("files")}<span class="size">{e.is_dir && t.counts[e.path] !== undefined ? num(t.counts[e.path]) : ""}</span>{/if}
        {#if shown.has("modified")}
          <span class="time">
            {#if e.name !== ".."}
              {@const ageChip = chip(e.modified)}
              <span class="age" class:chip={!!ageChip} style={ageChip} title={date(e.modified)}>{age(e.modified)}</span><span class="d">{date(e.modified)}</span>
            {/if}
          </span>
        {/if}
        {#if shown.has("commit")}
          {@const l = t.last?.[e.name]}
          <span class="time commit" title={l ? `${l.hash} · ${l.subject}\n${l.author} · ${date(l.time)}` : ""}>
            {#if l}<span>{day(l.time)}</span><span class="who">{l.author}</span>{:else if l === null}{tr("history.older")}{/if}
          </span>
        {/if}
        {#if shown.has("created")}<span class="time">{day(e.created)}</span>{/if}
      </div>
      {/if}
    {/snippet}
  </Rows>
</div>

<style>
  .details {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
    container-type: inline-size;
  }
  .cols {
    display: grid;
    grid-template-columns: var(--cols);
    align-items: center;
    height: var(--row);
    white-space: nowrap;
    padding: 0 8px;
    column-gap: 10px;
  }
  .cols > * {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .head {
    color: var(--header-fg);
    font-size: 0.85em;
    border-bottom: 1px solid var(--border-fg);
    outline: none;
  }
  .head button {
    font: inherit;
    color: inherit;
    background: none;
    border: 0;
    padding: 0;
    text-align: start;
    cursor: pointer;
  }
  .head .r {
    width: 100%;
    text-align: end;
  }
  .head button:hover {
    color: var(--panel-fg);
  }
  .head i {
    font-style: normal;
    font-family: var(--icon-font);
  }
  /* A narrow pane keeps the age chip and drops the date. */
  .narrow .d {
    display: none;
  }
  .r,
  .size {
    text-align: end;
  }
  /* The list itself is Rows.svelte's element, outside this style's scope. */
  .details :global(.rows) {
    flex: 1;
    overflow-y: auto;
    outline: none;
    padding: 0 4px 8px;
  }
  .row {
    cursor: default;
    user-select: none;
    border-radius: var(--r-sm);
    padding: 0 4px;
  }
  .row:hover {
    background: color-mix(in srgb, var(--cursor-bg) 40%, transparent);
  }
  .name {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .more {
    margin-inline-start: auto;
    flex: none;
    padding: 0 6px;
    font: inherit;
    line-height: 1.2;
    color: inherit;
    background: none;
    border: 1px solid transparent;
    border-radius: var(--r-sm);
    cursor: pointer;
    visibility: hidden;
  }
  .row:hover .more,
  .row.cursor.focused .more {
    visibility: visible;
  }
  .more:hover {
    border-color: currentColor;
  }
  /* A name goes the way its first letter does (dir="auto"): ".git" stays ".git" under a
     right-to-left language, and a long one keeps its start and ends in …; it is aligned as
     the column is. */
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    text-align: match-parent;
  }
  .hash {
    opacity: 0.6;
    font-size: 0.9em;
  }
  .icon {
    font-family: var(--icon-font);
    width: 1.25em;
    flex: none;
    text-align: center;
    font-size: 1.05em;
  }
  .directory .icon {
    color: var(--directory-fg);
  }
  .directory .label {
    color: var(--directory-fg);
    font-weight: var(--directory-weight);
  }
  .executable .label {
    color: var(--executable-fg);
  }
  .symlink .label {
    color: var(--symlink-fg);
    font-style: italic;
  }
  .hidden {
    opacity: 0.6;
  }
  /* Pick mode: a file the filter does not take. */
  .dimmed {
    opacity: 0.35;
  }
  .ext,
  .time {
    color: var(--hidden-fg);
  }
  .size {
    font-variant-numeric: tabular-nums;
  }
  .time {
    display: flex;
    align-items: center;
    gap: 8px;
    font-variant-numeric: tabular-nums;
  }
  .who {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .age {
    display: inline-block;
    min-width: 2.6em;
    text-align: center;
    border-radius: var(--r-sm);
    font-size: 0.8em;
    line-height: 1.5;
  }
  .graph {
    flex: none;
    overflow: visible;
  }
  .graph path {
    fill: none;
    stroke-width: 2;
  }
  .details {
    --lane-0: var(--git-branch-fg);
    --lane-1: var(--git-added-fg);
    --lane-2: var(--git-modified-fg);
    --lane-3: var(--git-renamed-fg);
    --lane-4: var(--git-untracked-fg);
    --lane-5: var(--symlink-fg);
  }
  /* Against the upstream: not pushed, not merged. */
  .side {
    flex: none;
    font-weight: bold;
  }
  .side-ahead { color: var(--git-added-fg); }
  .side-behind { color: var(--git-modified-fg); }
  /* A branch tip's name: HEAD's filled. */
  .ref {
    flex: none;
    padding: 0 6px;
    border-radius: var(--r-pill);
    font-size: 0.8em;
    border: 1px solid var(--git-branch-fg);
    color: var(--git-branch-fg);
  }
  .ref.head {
    background: var(--git-branch-fg);
    color: var(--panel-bg);
  }
  .tag {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
  }
  .git,
  .cloud {
    font-family: var(--icon-font);
    flex: none;
  }
  .cloud {
    opacity: 0.7;
  }
  .cmp { margin-left: 4px; font-weight: bold; }
  .cmp-only_left { color: var(--git-added-fg); }
  .cmp-newer_left { color: var(--git-modified-fg); }
  .cmp-newer_right { color: var(--git-renamed-fg); }
  .cmp-different { color: var(--git-conflict-fg); }
  .cmp-same,
  .cmp-only_right { color: var(--git-ignored-fg); }
  .git-modified { color: var(--git-modified-fg); }
  .git-added { color: var(--git-added-fg); }
  .git-untracked { color: var(--git-untracked-fg); }
  .git-deleted { color: var(--git-deleted-fg); }
  .git-renamed { color: var(--git-renamed-fg); }
  .git-conflict { color: var(--git-conflict-fg); font-weight: bold; }
  .git-ignored { color: var(--git-ignored-fg); }
  .marked {
    background: color-mix(in srgb, var(--marked-fg) 16%, transparent);
  }
  .marked .label {
    color: var(--marked-fg);
    font-weight: var(--marked-weight);
  }
  .cursor {
    outline: 1px solid var(--cursor-bg);
    outline-offset: -1px;
  }
  .cursor.focused {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
    outline: none;
  }
  .cursor.focused.marked {
    background: var(--marked-cursor-bg);
  }
</style>
