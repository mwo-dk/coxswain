<script>
  // Find duplicate files and folders (the engine is coxswain-core's dupes.rs): pick where to look,
  // scan, review the groups, mark the copies to remove, move them to the trash, each compared in
  // full with a copy that stays right before.
  import { ui, tab, otherTab, showInTab, watchJob, stopJob, refreshUndo } from "./app.svelte.js";
  import { invoke, convertFileSrc, size, date, basename, parent, previewKind, composing, inside as below, keepsOne, taken } from "./lib.js";
  import { t, tn, num } from "./i18n.svelte.js";

  const d = ui.modal;

  // ------------------------------------------------------------ where and how

  const home = ui.cfg.home;
  /** Candidate roots: both panes, favorites, then the drives. Checked ones get scanned. */
  const candidates = [...new Set([tab().dir, otherTab().dir, ...ui.favorites.flatMap((g) => g.paths), ...ui.disks.map((x) => x.mount)])];
  d.roots ??= Object.fromEntries(candidates.map((p) => [p, p === tab().dir]));
  d.minSize ??= 1024;
  d.hidden ??= false;
  d.folders ??= true;
  let extra = $state("");

  // Sizes stay as literals: size() would show 1024 B, and units are not translated elsewhere either.
  const SIZES = $derived([
    [1, t("dupes.any_size")],
    [1024, `${num(1)} ${t("unit.KB")}`],
    [100 * 1024, `${num(100)} ${t("unit.KB")}`],
    [1024 * 1024, `${num(1)} ${t("unit.MB")}`],
    [10 * 1024 * 1024, `${num(10)} ${t("unit.MB")}`],
  ]);

  async function addRoot() {
    const p = await invoke("resolve_path", { base: tab().dir, input: extra });
    if (p) d.roots[p] = true;
    extra = "";
  }

  // ------------------------------------------------------------ scanning

  const PHASES = ["dupes.phase.listing", "dupes.phase.head", "dupes.phase.whole", "dupes.phase.done"];

  async function scan() {
    const roots = Object.keys(d.roots).filter((p) => d.roots[p]);
    if (!roots.length) return;
    Object.assign(d, { scanning: true, report: null, error: "", progress: null, marked: {}, left: [] });
    const started = Date.now();
    const timer = setInterval(async () => (d.progress = await invoke("dupes_progress")), 200);
    try {
      d.report = await invoke("dupes_scan", { options: { roots, min_size: d.minSize, hidden: d.hidden, folders: d.folders } });
      d.seconds = (Date.now() - started) / 1000;
    } catch (e) {
      d.error = String(e);
    } finally {
      clearInterval(timer);
      d.scanning = false;
    }
  }

  if (d.autostart) {
    d.autostart = false;
    scan();
  }

  // ------------------------------------------------------------ marking

  /** Every group as { key, size, items: [{ path, modified?, folder? }] }; folders first. */
  const groups = $derived(
    d.report
      ? [
          ...d.report.folders.map((g, i) => ({ key: `d${i}`, size: g.size, files: g.files, wasted: g.wasted, folder: true, items: g.paths.map((path) => ({ path })) })),
          ...d.report.groups.map((g, i) => ({ key: `f${i}`, size: g.size, wasted: g.wasted, items: g.files })),
        ]
      : [],
  );
  const marked = $derived(Object.keys(d.marked ?? {}).filter((p) => d.marked[p]));
  const freed = $derived(groups.reduce((a, g) => a + g.items.filter((it) => d.marked?.[it.path]).length * g.size, 0));

  /** Whether `p` is one of `roots` or inside one: a copy inside a marked folder goes with it. */
  const inside = (p, roots) => roots.some((r) => below(p, r, ui.cfg.sep));
  const markedNow = () => Object.keys(d.marked).filter((p) => d.marked[p]);

  /** Mark or unmark one copy; a mark that would leave any group without a copy is refused. */
  function toggle(path) {
    if (!d.marked[path] && !keepsOne(groups, [...markedNow(), path], ui.cfg.sep)) {
      d.error = t("dupes.keep_one");
      return;
    }
    d.error = "";
    d.marked[path] = !d.marked[path];
  }

  /** Mark all copies but the one `keep` picks, in every group it decides; the marks of the
   *  others stay. A set of marks that would leave a group without a copy is refused. */
  function rule(keep) {
    // A set each copy's folders are looked up in: a rule over 50,000 groups does not slow with the marks.
    const m = new Set();
    for (const g of groups) {
      const left = g.items.filter((it) => !taken(it.path, m, ui.cfg.sep));
      const k = left.length ? keep({ ...g, items: left }) : null;
      if (!k) {
        for (const it of g.items) if (d.marked[it.path]) m.add(it.path);
        continue;
      }
      for (const it of g.items) if (it !== k) m.add(it.path);
    }
    // A mark kept from before can hold a copy kept here (nested folders): the marks stay as they were.
    if (!keepsOne(groups, [...m], ui.cfg.sep)) return void (d.error = t("dupes.keep_one"));
    d.error = "";
    d.marked = Object.fromEntries([...m].map((p) => [p, true]));
  }
  const newest = (g) => (g.folder ? null : g.items.reduce((a, b) => (b.modified > a.modified ? b : a)));
  const oldest = (g) => (g.folder ? null : g.items.reduce((a, b) => (b.modified < a.modified ? b : a)));
  let keepUnder = $state("");
  const under = (g) => g.items.find((it) => keepUnder && inside(it.path, [keepUnder]));

  async function trash() {
    // Group by group, folders first: a copy that stays is read once for its group.
    const paths = groups.flatMap((g) => g.items.filter((it) => d.marked[it.path]).map((it) => it.path));
    if (!keepsOne(groups, paths, ui.cfg.sep)) return void (d.error = t("dupes.keep_one"));
    const m = new Set(paths);
    const some = groups.filter((g) => g.items.some((it) => m.has(it.path))).map((g) => g.items.map((it) => it.path));
    ui.modal = {
      kind: "confirm",
      feature: "duplicates",
      title: t("dupes.confirm_title"),
      text: `${tn("dupes.confirm_text", paths.length, { size: size(freed) })} ${t("dupes.confirm_check")}`,
      ok: t("dupes.confirm_ok"),
      run: () => move(paths, some),
    };
  }

  /** `paths` to the bin; `some`: the groups they are in, each its copies' paths. */
  async function move(paths, some) {
    ui.modal = d; // back to the results, with how far it is
    Object.assign(d, { moving: true, error: "", left: [] });
    const ended = watchJob("");
    try {
      const r = await invoke("dupes_bin", { groups: some, marked: paths });
      // What was in a trashed folder went with it; the waste is counted again as dupes.rs does.
      const gone = new Set(r.gone);
      const drop = (g, key) => {
        const list = g[key].filter((x) => !taken(x.path ?? x, gone, ui.cfg.sep));
        return { ...g, [key]: list, wasted: g.size * (list.length - 1) };
      };
      d.report.folders = d.report.folders.map((g) => drop(g, "paths")).filter((g) => g.paths.length > 1);
      d.report.groups = d.report.groups.map((g) => drop(g, "files")).filter((g) => g.files.length > 1);
      d.report.wasted = [...d.report.folders, ...d.report.groups].reduce((a, g) => a + g.wasted, 0);
      // Stopped: what was not reached keeps its mark.
      const left = new Set(r.left.map(([p]) => p));
      d.marked = r.stopped ? Object.fromEntries(paths.filter((p) => !left.has(p) && !taken(p, gone, ui.cfg.sep)).map((p) => [p, true])) : {};
      d.left = r.left;
      ui.status = [r.stopped ?? tn("dupes.trashed", r.gone.length), r.left.length ? t("dupes.left", { n: num(r.left.length) }) : ""].filter(Boolean).join(" · ");
    } catch (e) {
      d.error = String(e);
    } finally {
      d.moving = false;
      ended();
      refreshUndo();
    }
    // Closed meanwhile: what was left alone is shown all the same.
    if (d.left.length && !ui.modal) ui.modal = d;
  }

  function show(path) {
    ui.modal = null;
    const tb = tab();
    showInTab(tb, path);
  }

  const close = () => {
    if (d.scanning) invoke("dupes_cancel");
    ui.modal = null;
  };
  const isImage = (p) => previewKind({ name: basename(p) }) === "image";
</script>

<div class="dupes" role="dialog" aria-modal="true" aria-label={t("dupes.title")}>
  <header>
    <h2>{"\u{f0c5}"} {t("dupes.title")}</h2>
    <button class="x" title={t("dupes.close")} onclick={close}>×</button>
  </header>

  <section class="setup">
    <div class="roots">
      <span class="label">{t("dupes.look_in")}</span>
      {#each Object.keys(d.roots) as p (p)}
        <label class="chip" class:on={d.roots[p]} title={p}>
          <input type="checkbox" bind:checked={d.roots[p]} disabled={d.scanning || d.moving} />
          {p === home ? "~" : p.startsWith(home + ui.cfg.sep) ? "~" + ui.cfg.sep + p.slice(home.length + 1) : p}
        </label>
      {/each}
      <input class="add" bind:value={extra} placeholder={t("dupes.add_folder")} spellcheck="false" onkeydown={(e) => e.key === "Enter" && !composing(e) && (e.stopPropagation(), addRoot())} />
    </div>
    <div class="opts">
      <label>{t("dupes.min_size")}
        <select bind:value={d.minSize} disabled={d.scanning || d.moving}>{#each SIZES as [v, l] (v)}<option value={v}>{l}</option>{/each}</select>
      </label>
      <label><input type="checkbox" bind:checked={d.hidden} disabled={d.scanning || d.moving} /> {t("dupes.hidden")}</label>
      <label><input type="checkbox" bind:checked={d.folders} disabled={d.scanning || d.moving} /> {t("dupes.folders")}</label>
      {#if d.scanning}
        <button class="primary" onclick={() => invoke("dupes_cancel")}>{t("common.cancel")}</button>
      {:else if d.moving}
        <button class="primary" disabled={ui.job?.stopping} onclick={stopJob}>{t("searchable.stop")}</button>
      {:else}
        <button class="primary" disabled={!Object.values(d.roots).some(Boolean)} onclick={scan}>{d.report ? t("dupes.scan_again") : t("dupes.scan")}</button>
      {/if}
    </div>
  </section>

  {#if d.scanning}
    {@const p = d.progress}
    <section class="progress">
      <p>{tn(p?.phase ? "dupes.progress_counted" : "dupes.progress", p?.files ?? 0, { phase: t(PHASES[p?.phase ?? 0]), done: num(p?.done ?? 0), total: num(p?.total ?? 0), size: size(p?.bytes ?? 0) })}</p>
      <div class="bar"><div style:width="{p?.phase && p.total ? (100 * p.done) / p.total : 0}%"></div></div>
    </section>
  {:else if d.moving}
    {@const j = ui.job}
    <section class="progress">
      <p>{j ? t(j.all > 1 ? "status.busy_of" : "status.busy", { what: j.name, n: j.at + 1, all: j.all }) : t("dupes.confirm_title")}{j?.bytes ? ` · ${j.bytes}` : ""}{j?.stopping ? ` · ${t("searchable.stopping")}` : ""}</p>
      <div class="bar"><div style:width="{j ? (100 * (j.at + (j.part ?? 0))) / Math.max(j.all, 1) : 0}%"></div></div>
      <p class="hint">{t("dupes.confirm_check")}</p>
    </section>
  {:else if !d.report}
    <!-- Before a scan: what to do, and that nothing goes without asking. -->
    <section class="summary"><p class="hint">{t("dupes.before_scan")}</p></section>
  {:else}
    <section class="summary">
      <p>
        <b>{tn("dupes.groups", groups.length)}</b> · <b>{t("dupes.freeable", { size: size(d.report.wasted) })}</b> ·
        {tn("dupes.scanned", d.report.scanned_files, { size: size(d.report.scanned_bytes), s: num(d.seconds ?? 0, { minimumFractionDigits: 1, maximumFractionDigits: 1 }), read: size(d.report.hashed_bytes) })}
      </p>
      <div class="rules">
        <button onclick={() => rule(newest)}>{t("dupes.keep_newest")}</button>
        <button onclick={() => rule(oldest)}>{t("dupes.keep_oldest")}</button>
        <button disabled={!keepUnder} onclick={() => rule(under)}>{t("dupes.keep_under")}</button>
        <select bind:value={keepUnder} aria-label={t("dupes.keep_under")}>
          <option value="">{t("dupes.choose_folder")}</option>
          {#each Object.keys(d.roots).filter((p) => d.roots[p]) as p (p)}<option value={p}>{p}</option>{/each}
        </select>
        <button onclick={() => (d.marked = {})}>{t("dupes.clear_marks")}</button>
      </div>
    </section>
    {#if d.left?.length}
      <!-- What did not go to the bin, and why, until the next move or scan. -->
      <section class="left" role="alert">
        <b>{t("dupes.left", { n: num(d.left.length) })}</b>
        <ul>
          {#each d.left as [p, why] (p)}<li><bdi>{p}</bdi>: {why}</li>{/each}
        </ul>
      </section>
    {/if}
    <ul class="groups">
      {#each groups.slice(0, 500) as g (g.key)}
        <li class="group">
          <div class="ghead">
            <span class="glyph">{g.folder ? "\u{f07b}" : "\u{f0c5}"}</span>
            <b>{g.folder ? tn("dupes.identical_folders", g.items.length) : tn("dupes.copies", g.items.length)}</b>
            <span>{g.folder ? tn("dupes.each_files", g.files, { size: size(g.size) }) : t("dupes.each", { size: size(g.size) })}</span>
            <span class="waste">{t("dupes.extra", { size: size(g.wasted) })}</span>
          </div>
          {#each g.items as it (it.path)}
            <div class="copy" class:marked={d.marked[it.path]}>
              <input type="checkbox" checked={!!d.marked[it.path]} onchange={(e) => (toggle(it.path), (e.currentTarget.checked = !!d.marked[it.path]))} title={t("dupes.mark_tip")} />
              {#if !g.folder && isImage(it.path)}<img src={convertFileSrc(it.path)} alt="" loading="lazy" />{:else}<span class="glyph">{g.folder ? "\u{f07b}" : "\u{f15b}"}</span>{/if}
              <span class="path" title={it.path}><bdi><span class="dir">{parent(it.path)}/</span>{basename(it.path)}</bdi></span>
              {#if it.modified}<span class="when">{date(it.modified)}</span>{/if}
              <button class="show" title={t("dupes.show_tip")} onclick={() => show(it.path)}>{t("common.show")}</button>
            </div>
          {/each}
        </li>
      {:else}
        <li class="none">{t("dupes.none")}</li>
      {/each}
      {#if groups.length > 500}<li class="none">{t("dupes.top_500")}</li>{/if}
    </ul>
  {/if}

  <footer>
    {#if d.error}<span class="err">{d.error}</span>{/if}
    <span class="grow">{marked.length ? tn("dupes.marked", marked.length, { size: size(freed) }) : ""}</span>
    <button class="primary danger" disabled={!marked.length || d.moving} onclick={trash}>{t("dupes.trash_marked")}</button>
  </footer>
</div>

<style>
  .dupes {
    position: fixed;
    inset: 4vh 4vw;
    z-index: 11;
    display: flex;
    flex-direction: column;
    background: var(--dialog-bg);
    color: var(--dialog-fg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow);
    overflow: hidden;
  }
  header,
  footer {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 16px;
  }
  header {
    border-bottom: 1px solid var(--border-fg);
  }
  footer {
    border-top: 1px solid var(--border-fg);
  }
  h2 {
    margin: 0;
    flex: 1;
    font-size: 1.05em;
    font-family: var(--icon-font), var(--font), var(--scripts);
  }
  button {
    font: inherit;
    color: inherit;
    background: none;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    padding: 4px 12px;
    cursor: pointer;
  }
  button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .x {
    border: 0;
    font-size: 1.3em;
    padding: 0 6px;
  }
  .primary {
    background: var(--accent-bg);
    color: var(--accent-fg);
    border-color: transparent;
  }
  .danger {
    background: var(--git-deleted-fg);
  }
  .setup,
  .summary,
  .progress {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 16px;
    border-bottom: 1px solid var(--border-fg);
  }
  .left {
    padding: 8px 16px;
    max-height: 30%;
    overflow: auto;
    font-size: 0.9em;
    border-bottom: 1px solid var(--border-fg);
  }
  .left ul {
    margin: 4px 0 0;
    padding-inline-start: 18px;
    overflow-wrap: anywhere;
  }
  .roots,
  .opts,
  .rules {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .label {
    color: var(--hidden-fg);
    font-size: 0.9em;
  }
  .chip {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 10px 2px 6px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r-pill);
    font-size: 0.9em;
    max-width: 22em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chip.on {
    border-color: var(--accent-bg);
  }
  .add,
  select {
    font: inherit;
    font-size: 0.9em;
    color: var(--dialog-input-fg);
    background: var(--dialog-input-bg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    padding: 3px 8px;
  }
  .opts label {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 0.9em;
  }
  .opts .primary {
    margin-inline-start: auto;
  }
  p {
    margin: 0;
  }
  .bar {
    height: 6px;
    border-radius: var(--r-sm);
    background: var(--dialog-input-bg);
    overflow: hidden;
  }
  .bar div {
    height: 100%;
    background: var(--accent-bg);
    transition: width 0.2s;
  }
  .groups {
    flex: 1;
    overflow: auto;
    list-style: none;
    margin: 0;
    padding: 8px 16px;
  }
  .group {
    margin-bottom: 10px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    overflow: hidden;
  }
  .ghead {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    background: color-mix(in srgb, var(--dialog-input-bg) 70%, transparent);
    font-size: 0.9em;
  }
  .waste {
    margin-inline-start: auto;
    color: var(--git-modified-fg);
  }
  .copy {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 4px 10px;
    border-top: 1px solid color-mix(in srgb, var(--border-fg) 50%, transparent);
  }
  .copy.marked .path {
    text-decoration: line-through;
    color: var(--git-deleted-fg);
  }
  .copy img {
    width: 40px;
    height: 30px;
    object-fit: cover;
    border-radius: var(--r-sm);
    flex: none;
  }
  .glyph {
    font-family: var(--icon-font);
    color: var(--directory-fg);
    width: 40px;
    text-align: center;
    flex: none;
  }
  .ghead .glyph {
    width: auto;
  }
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    direction: rtl;
    text-align: left;
  }
  .dir {
    color: var(--hidden-fg);
  }
  .when {
    color: var(--hidden-fg);
    font-size: 0.85em;
    font-variant-numeric: tabular-nums;
  }
  .show {
    padding: 1px 8px;
    font-size: 0.85em;
  }
  .none {
    color: var(--hidden-fg);
    padding: 10px 0;
  }
  .grow {
    flex: 1;
    color: var(--hidden-fg);
  }
  .err {
    color: var(--git-deleted-fg);
  }
</style>
