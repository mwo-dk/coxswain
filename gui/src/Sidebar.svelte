<script>
  import { ui, tab, cd, openSpace, openBin, openStorage, binAct, actionLabel } from "./app.svelte.js";
  import { invoke, basename, size } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import { untrack } from "svelte";

  let collapsed = $state({});
  /** Cloud storage's place and how many stores config.toml names; none while it names none.
   *  Asked again when the settings change. */
  let storage = $state(null);
  $effect(() => {
    void ui.cfg;
    invoke("storage_place").then((p) => (storage = p), () => (storage = null));
  });
  const here = $derived(tab()?.dir);

  const go = (path) => {
    const tb = tab();
    if (tb) cd(tb, path);
  };

  const saveFavorites = () => invoke("save_favorites", { favorites: $state.snapshot(ui.favorites) }).catch((e) => (ui.status = String(e)));

  function addHere(g) {
    if (here && !g.paths.includes(here)) {
      g.paths.push(here);
      saveFavorites();
    }
  }

  function remove(g, p) {
    g.paths = g.paths.filter((x) => x !== p);
    saveFavorites();
  }

  function addGroup() {
    ui.modal = {
      kind: "input",
      title: t("sidebar.new_group_title"),
      label: t("sidebar.name"),
      value: "",
      ok: t("verb.create"),
      run: (name) => {
        if (!name.trim()) return;
        ui.favorites.push({ name: name.trim(), paths: [] });
        saveFavorites();
      },
    };
  }

  /** A drive's menu (a right-click on it, or its ⋯): open it, or see where its space goes. */
  function driveMenu(e, d) {
    e.preventDefault();
    e.stopPropagation();
    ui.modal = {
      kind: "menu",
      title: d.label,
      direct: false,
      filter: "",
      cursor: 0,
      items: [
        { key: "", label: t("sidebar.open_drive"), run: () => go(d.mount) },
        { key: ui.cfg.actions.space_view?.[1] ?? "", label: t("space.open"), run: () => openSpace(tab(), d.mount) },
      ],
    };
  }

  /** Pin, unpin or remove a repository of the list; the list comes back in its order. */
  const editRepo = (r, { pin = false, remove = false }) =>
    invoke("repo_edit", { path: r.path, pin, remove }).then((list) => (ui.recent = list), (e) => (ui.status = String(e)));

  /** A repository's menu (a right-click on it, or its ⋯): pin or unpin it, take it out. */
  function repoMenu(e, r) {
    e.preventDefault();
    e.stopPropagation();
    ui.modal = {
      kind: "menu",
      feature: "sidebar",
      title: basename(r.path),
      direct: false,
      filter: "",
      cursor: 0,
      items: [
        { key: "", label: t("sidebar.open_drive"), run: () => go(r.path) },
        { key: "", label: t(r.pinned ? "sidebar.unpin_repo" : "sidebar.pin_repo"), run: () => editRepo(r, { pin: !r.pinned }) },
        { key: "Delete", label: t("sidebar.remove_repo"), run: () => editRepo(r, { remove: true }) },
      ],
    };
  }

  /** The bin's menu (a right-click on its row, or its ⋯): open it, or empty it. */
  function binMenu(e) {
    e.preventDefault();
    e.stopPropagation();
    const key = (n) => ui.cfg.actions[n]?.[1] ?? "";
    ui.modal = {
      kind: "menu",
      feature: "bin",
      title: t("sidebar.bin"),
      direct: false,
      filter: "",
      cursor: 0,
      items: [
        { key: key("bin"), label: actionLabel("bin"), run: () => openBin() },
        ...(ui.bin?.open && ui.bin.count ? [{ key: key("bin_empty"), label: actionLabel("bin_empty"), run: () => binAct("empty") }] : []),
      ],
    };
  }

  // The order follows Settings at once.
  $effect(() => {
    ui.cfg.settings?.repos_order;
    untrack(() => invoke("repos").then((list) => (ui.recent = list), () => {}));
  });
  // What a right-click and Delete do on the list: said the first few times it is there.
  let hinted = false;
  $effect(() => {
    if (!ui.recent.length || hinted) return;
    hinted = true;
    invoke("hint_once", { id: "repos" }).then((due) => due && !ui.status && (ui.status = t("hint.repos")), () => {});
  });

  function groupMenu(e, g, i) {
    e.preventDefault();
    ui.modal = {
      kind: "menu",
      title: g.name,
      direct: false,
      filter: "",
      cursor: 0,
      items: [
        { key: "", label: t("sidebar.add_here"), run: () => addHere(g) },
        {
          key: "",
          label: t("sidebar.rename_group"),
          run: () =>
            (ui.modal = {
              kind: "input",
              title: t("sidebar.rename_group"),
              label: t("sidebar.name"),
              value: g.name,
              ok: t("common.rename"),
              run: (n) => {
                if (n.trim()) g.name = n.trim();
                saveFavorites();
              },
            }),
        },
        {
          key: "",
          label: t("sidebar.delete_group"),
          run: () => {
            ui.favorites.splice(i, 1);
            saveFavorites();
          },
        },
      ],
    };
  }
</script>

{#snippet section(id, title, extra)}
  <button class="head" onclick={() => (collapsed[id] = !collapsed[id])} aria-expanded={!collapsed[id]}>
    <span class="chev" class:closed={collapsed[id]}>{"\u{f078}"}</span>
    <span class="title">{title}</span>
    {@render extra?.()}
  </button>
{/snippet}

{#snippet row(path, label, icon, color, trailing)}
  <li>
    <button class="row" class:here={path === here} class:drop={ui.dropDir === path} data-drop={path} title={path} onclick={() => go(path)}>
      <span class="icon" style:color>{icon}</span>
      <span class="label">{label}</span>
      {@render trailing?.()}
    </button>
  </li>
{/snippet}

<nav class="sidebar" aria-label={t("sidebar.places")}>
  {@render section("places", t("sidebar.places"))}
  {#if !collapsed.places}
    <ul>
      {#each ui.places as p (p.path)}
        {@render row(p.path, p.name, p.icon, "var(--directory-fg)")}
      {/each}
    </ul>
  {/if}

  {@render section("drives", t("sidebar.drives"))}
  {#if !collapsed.drives}
    <ul>
      {#each ui.disks as d (d.mount)}
        {@const used = 1 - d.free / d.total}
        <li>
          <button class="row drive" class:here={d.mount === here} class:drop={ui.dropDir === d.mount} data-drop={d.mount} title="{d.device} · {d.mount}" onclick={() => go(d.mount)} oncontextmenu={(e) => driveMenu(e, d)}>
            <span class="icon">{d.removable ? "\u{f0287}" : "\u{f02ca}"}</span>
            <span class="label">
              <span class="drive-name"><span>{d.label}</span><small>{t("sidebar.free", { size: size(d.free) })}</small></span>
              <span class="bar"><span style:width="{used * 100}%" class:full={used > 0.9}></span></span>
            </span>
            <span class="more space-btn" role="button" tabindex="-1" title={`${t("space.open")} (${ui.cfg.actions.space_view?.[1] ?? ""})`} aria-label={t("space.open")} onclick={(e) => { e.stopPropagation(); openSpace(tab(), d.mount); }} onkeydown={() => {}}>{"\u{f200}"}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  <!-- FreeBSD: boot environments and jails. One not mounted (or not readable) is listed, not opened.
       Clouds: one entry per account its sync app or mount keeps on this machine. -->
  {#each [["cloud", "sidebar.clouds", "\u{f0c2}"], ["boot", "sidebar.boot_envs", "\u{f0a0}"], ["jail", "sidebar.jails", "\u{f023}"]] as [kind, title, icon] (kind)}
    {@const list = [...ui.clouds, ...ui.bsdPlaces].filter((p) => p.kind === kind)}
    {#if list.length}
      {@render section(kind, t(title))}
      {#if !collapsed[kind]}
        <ul>
          {#each list as p (p.name)}
            <li>
              <button class="row" class:here={p.path === here} class:off={!p.path} title={[p.path, p.note].filter(Boolean).join("\n")}
                onclick={() => (p.path ? go(p.path) : (ui.status = t(kind === "boot" ? "bsd.not_mounted" : "bsd.not_readable", { name: p.name })))}>
                <span class="icon" style:color="var(--directory-fg)">{icon}</span>
                <span class="label">{p.name}{#if p.note}<small class="note"> {p.note}</small>{/if}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    {/if}
  {/each}

  <!-- The system's bin: what is in it, and its size; it opens as a panel (in Finder on a Mac
       without Full Disk Access). -->
  {#if ui.bin}
    <ul class="bin">
      <li>
        <button class="row drive" class:here={ui.bin.path === here} title={`${actionLabel("bin")}\n${t("sidebar.bin_tip")}`} onclick={() => openBin()} oncontextmenu={binMenu}>
          <span class="icon" style:color="var(--directory-fg)">{"\u{f1f8}"}</span>
          <span class="label"><span class="drive-name"><span>{t("sidebar.bin")}</span><small>{ui.bin.open ? ui.bin.text : t("bin.finder_row")}</small></span></span>
          <span class="more" role="button" tabindex="-1" title={t("sidebar.bin_tip")} aria-label={t("sidebar.bin_tip")} onclick={binMenu} onkeydown={() => {}}>⋯</span>
        </button>
      </li>
    </ul>
  {/if}

  <!-- Cloud storage: the object stores named in config.toml, read-only (`storage`). -->
  {#if storage}
    <ul class="bin">
      <li>
        <button class="row drive" class:here={!!here && here.startsWith(storage[0])} title={`${actionLabel("cloud_storage")}\n${t("sidebar.storage_tip")}`} onclick={() => openStorage()}>
          <span class="icon" style:color="var(--directory-fg)">{"\u{f0c2}"}</span>
          <span class="label"><span class="drive-name"><span>{t("sidebar.storage")}</span><small>{t("storage.goto_row", { n: storage[1] })}</small></span></span>
        </button>
      </li>
    </ul>
  {/if}

  {#each ui.favorites as g, gi (gi)}
    {#snippet add()}
      <span class="add" role="button" tabindex="-1" title={t("sidebar.add_here")} onclick={(e) => { e.stopPropagation(); addHere(g); }} onkeydown={() => {}}>+</span>
      <span class="more" role="button" tabindex="-1" title={t("sidebar.group_actions")} aria-label={t("sidebar.group_actions")} onclick={(e) => { e.stopPropagation(); groupMenu(e, g, gi); }} onkeydown={() => {}}>⋯</span>
    {/snippet}
    <div oncontextmenu={(e) => groupMenu(e, g, gi)} role="group">
      {@render section(`fav${gi}`, g.name, add)}
    </div>
    {#if !collapsed[`fav${gi}`]}
      <ul>
        {#each g.paths as p (p)}
          {#snippet x()}
            <span class="remove" role="button" tabindex="-1" title={t("common.remove")} onclick={(e) => { e.stopPropagation(); remove(g, p); }} onkeydown={() => {}}>×</span>
          {/snippet}
          {@render row(p, basename(p) || p, "\u{f005}", "var(--marked-fg)", x)}
        {:else}
          <li class="empty">{t("sidebar.empty_group")}</li>
        {/each}
      </ul>
    {/if}
  {/each}
  <button class="new-group" onclick={addGroup}>{t("sidebar.new_group")}</button>

  {#if ui.recent.length}
    {@render section("repos", t("sidebar.repos"))}
    {#if !collapsed.repos}
      <ul>
        {#each ui.recent as r (r.path)}
          <li>
            <button class="row repo-row" class:here={r.path === here} class:drop={ui.dropDir === r.path} data-drop={r.path} title={r.pinned ? `${r.path}\n${t("sidebar.repo_pinned")}` : r.path}
              onclick={() => go(r.path)} oncontextmenu={(e) => repoMenu(e, r)}
              onkeydown={(e) => e.key === "Delete" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey && (e.preventDefault(), e.stopPropagation(), editRepo(r, { remove: true }))}>
              <span class="icon" style:color="var(--git-branch-fg)">{"\u{e702}"}</span>
              <span class="label">{basename(r.path)}</span>
              {#if r.pinned}<span class="pin" aria-label={t("sidebar.repo_pinned")}>{"\u{f0403}"}</span>{/if}
              <span class="more" role="button" tabindex="-1" title={t("sidebar.repo_actions")} aria-label={t("sidebar.repo_actions")} onclick={(e) => { e.stopPropagation(); repoMenu(e, r); }} onkeydown={() => {}}>⋯</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</nav>

<style>
  .pin {
    font-family: var(--icon-font);
    color: var(--hidden-fg);
    padding: 0 4px;
  }
  .bin {
    margin-top: 8px;
  }
  /* "Bin" stays whole; what it holds gives way. */
  .bin .drive-name > span {
    flex-shrink: 0;
  }
  .bin .drive-name small {
    flex-shrink: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row.off {
    opacity: 0.55;
  }
  .note {
    color: var(--hidden-fg);
    margin-inline-start: 0.5em;
  }
  .sidebar {
    height: 100%;
    overflow-y: auto;
    background: var(--sidebar-bg);
    color: var(--sidebar-fg);
    padding: 6px 6px 12px;
    box-sizing: border-box;
    scrollbar-width: thin;
  }
  button {
    font: inherit;
    color: inherit;
    background: none;
    border: 0;
    cursor: pointer;
    text-align: start;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    padding: 10px 6px 4px;
    font-size: 0.78em;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--hidden-fg);
  }
  .head .title {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chev {
    font-family: var(--icon-font);
    font-size: 0.8em;
    transition: transform 0.15s;
  }
  .chev.closed {
    transform: rotate(-90deg);
  }
  .add,
  .more,
  .remove {
    visibility: hidden;
    padding: 0 6px;
    border-radius: var(--r-sm);
    font-size: 1.2em;
    line-height: 1;
  }
  .head:hover .add,
  .row:hover .remove {
    visibility: visible;
  }
  .more {
    visibility: visible;
    opacity: 0.6;
  }
  .space-btn {
    font-family: var(--icon-font);
    font-size: 1em;
    align-self: center;
  }
  .add:hover,
  .more:hover,
  .remove:hover {
    background: var(--cursor-bg);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: var(--row);
    padding: 2px 8px;
    border-radius: var(--r);
  }
  .row:hover {
    background: color-mix(in srgb, var(--cursor-bg) 55%, transparent);
  }
  .row.here {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
  }
  .icon {
    font-family: var(--icon-font);
    width: 1.2em;
    text-align: center;
    flex: none;
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .drive .label {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 3px 0;
  }
  .drive-name {
    display: flex;
    justify-content: space-between;
    gap: 6px;
  }
  /* A long name (`C: Windows`) gives way, never the free space. */
  .drive-name > span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .drive-name small {
    flex-shrink: 0;
    color: var(--hidden-fg);
  }
  .bar {
    height: 3px;
    border-radius: var(--r-sm);
    background: var(--border-fg);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent-bg);
  }
  .bar span.full {
    background: var(--git-deleted-fg);
  }
  .empty {
    padding: 2px 10px;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
  .new-group {
    margin: 8px 6px 0;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
  .new-group:hover {
    color: var(--sidebar-fg);
  }
</style>
