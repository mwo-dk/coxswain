<script>
  // Thumbnails: images show themselves, everything else its icon. Arrow keys move in 2D
  // (handled in App, which reads the column count from `data-cols`).
  import { untrack } from "svelte";
  import { openItem, pickDim, toggleMark, dragOut, rowContext, rowMenu, gitFacts } from "./app.svelte.js";
  import { invoke, convertFileSrc, isOdd, previewKind, TAG_COLORS, MEDIA_TOOL } from "./lib.js";
  import { ui } from "./app.svelte.js";
  import { t as tr } from "./i18n.svelte.js";

  /** @type {{ t: any, active: boolean, onfocus: Function }} */
  let { t, active, onfocus } = $props();
  /** A picture's tile: the file itself, or inside an archive a small PNG of it made in memory as
   *  the archive unpacks it (`?thumb`, no copy on the disk). */
  const pic = (e) => convertFileSrc(e.path) + (t.archive ? `?thumb&v=${e.modified}-${e.size}` : "");
  /** Tiles whose picture could not be read (locked, too large, no picture): their icon instead. */
  let broken = $state(new Set());
  const fail = (e) => (broken = new Set([...broken, e.path]));
  // Another folder, or the same listed again (a password given): every tile tried anew.
  $effect(() => {
    t.items;
    broken = new Set();
  });
  let grid = $state();
  let tiles = $state();
  let cols = $state(1);
  // Only the rows of tiles in view are in the DOM (a folder of 10,000 photos costs what a
  // screenful does); the rest is padding of the right height, on an inner box (padding on
  // the scrolling one would make it that tall). Tiles are all one height, measured from the
  // first one, since it follows the pane's width.
  let top = $state(0);
  let height = $state(0);
  let tileH = $state(120);
  /** The tiles' gap and padding, as in the style below; rows rendered beyond the edges. */
  const GAP = 6, PAD = 8, OVER = 2;
  const step = $derived(tileH + GAP);
  const rows = $derived(Math.ceil(t.items.length / cols));
  // Taller than WebKit lays out (a million files): a box of `MAX` pixels, scrolled through
  // `scale` times faster; `at` is how far down the whole grid the view is (as in Rows).
  const MAX = 2 ** 24;
  const full = $derived(rows * step + 2 * PAD);
  const box = $derived(Math.min(full, MAX));
  const scale = $derived(box > height ? Math.max(1, (full - height) / (box - height)) : 1);
  const at = $derived(top * scale);
  const first = $derived(Math.max(0, Math.min(rows, Math.floor((at - PAD) / step)) - OVER));
  const last = $derived(Math.min(rows, Math.ceil((at + height) / step) + OVER));
  const padTop = $derived(Math.max(0, top + PAD + first * step - at));

  function measure() {
    cols = getComputedStyle(tiles).gridTemplateColumns.split(" ").length;
    height = grid.clientHeight;
    tileH = tiles.firstElementChild?.offsetHeight || untrack(() => tileH);
  }

  // ponytail: the webview decodes full-size images; a thumbnail cache if big photo folders get slow.
  $effect(() => {
    if (!grid || !tiles) return;
    untrack(measure);
    const ro = new ResizeObserver(measure);
    ro.observe(grid);
    return () => ro.disconnect();
  });
  // The first tiles of a folder are the ones to measure (an empty folder had none).
  $effect(() => {
    if (tiles && t.items.length) untrack(measure);
  });

  // The cursor kept in view, as scrollIntoView would.
  $effect(() => {
    if (!grid || !height || t.cursor < 0) return;
    t.items.listed; // a new list brings its cursor into view too
    const y = PAD + Math.floor(t.cursor / cols) * step;
    const now = grid.scrollTop * scale;
    if (y < now) grid.scrollTop = (y - PAD) / scale;
    else if (y + tileH > now + height) grid.scrollTop = (y + tileH + PAD - height) / scale;
    top = grid.scrollTop;
  });

  function click(ev, i) {
    onfocus();
    t.cursor = i;
    if (ev.ctrlKey || ev.metaKey) toggleMark(t, i);
  }
</script>

{#snippet icon(e)}
  <span class="icon" class:dir={e.is_dir} style:color={e.icon.color || null}>{e.name === ".." ? "\u{f062}" : e.icon.glyph}</span>
{/snippet}

<div
  class="grid"
  bind:this={grid}
  data-cols={cols}
  role="listbox"
  tabindex="-1"
  aria-label={t.dir}
  onscroll={(ev) => (top = ev.currentTarget.scrollTop)}
>
  <div class="tiles" bind:this={tiles} style:padding-top="{padTop}px" style:padding-bottom="{Math.max(PAD, box - padTop - (last - first) * step)}px">
    {#each t.items.slice(first * cols, last * cols) as e, j (e.name === ".." ? "\0.." : isOdd(e.path) ? `\0${first * cols + j}` : e.path)}
      {@const i = first * cols + j}
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <div
        role="option"
        tabindex="-1"
        aria-selected={i === t.cursor}
        class="tile"
        class:hidden={e.hidden}
        class:dimmed={pickDim(e)}
        class:marked={e.m}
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
        title={[e.name, ...(ui.facts[e.path] ?? [])].join("\n")}
        onmouseenter={e.is_dir ? () => gitFacts(e.path) : undefined}
      >
        <div class="thumb">
          <!-- A picture only in the cloud is not drawn: that would download it. -->
          {#if broken.has(e.path)}
            {@render icon(e)}
          {:else if previewKind(e) === "image" && !e.online}
            <img src={pic(e)} alt="" loading="lazy" decoding="async" draggable="false" onerror={() => fail(e)} />
          {:else if previewKind(e) === "picture" && !e.online}
            <!-- An old picture: a small PNG the core makes once and keeps (old_picture). -->
            {#await invoke("old_picture", { path: e.path, page: 0, side: 256 }) then r}
              {#if r}<img src={convertFileSrc(r.file)} alt="" decoding="async" draggable="false" />{:else}{@render icon(e)}{/if}
            {:catch}
              {@render icon(e)}
            {/await}
          {:else if previewKind(e) === "gpx" && !e.online}
            <!-- A GPX file's tracks, drawn by the core (gpx_map). -->
            {#await invoke("gpx_map", { path: e.path }) then file}
              {#if file}<img src={convertFileSrc(file)} alt="" decoding="async" draggable="false" />{:else}{@render icon(e)}{/if}
            {:catch}
              {@render icon(e)}
            {/await}
          {:else if MEDIA_TOOL[previewKind(e)] && !previewKind(e).startsWith("audio") && !e.online}
            <!-- A video's frame, a HEIC, GIMP or RAW photo: ffmpeg or ImageMagick makes it once,
                 only when it runs without a pull (media_thumbnail). -->
            {#await invoke("media_thumbnail", { path: e.path, tool: MEDIA_TOOL[previewKind(e)] }) then file}
              {#if file}<img src={convertFileSrc(file)} alt="" decoding="async" draggable="false" />{:else}{@render icon(e)}{/if}
            {:catch}
              {@render icon(e)}
            {/await}
          {:else if previewKind(e) === "drawio" && !e.online}
            <!-- A .drawio.svg or .drawio.png shows itself; a .drawio file its first page, drawn
                 once by draw.io when its exports are on (drawio_thumbnail). -->
            {#if /\.(svg|png)$/i.test(e.name)}
              <img src={pic(e)} alt="" loading="lazy" decoding="async" draggable="false" onerror={() => fail(e)} />
            {:else if ui.cfg.settings.drawio}
              {#await invoke("drawio_thumbnail", { path: e.path }) then file}
                {#if file}<img src={convertFileSrc(file)} alt="" decoding="async" draggable="false" />{:else}{@render icon(e)}{/if}
              {:catch}
                {@render icon(e)}
              {/await}
            {:else}
              {@render icon(e)}
            {/if}
          {:else}
            {@render icon(e)}
          {/if}
        </div>
        <span class="label" dir="auto">
          {#if e.tag}<span class="tag" style:background={TAG_COLORS[e.tag]}></span>{/if}{#if e.online}<span class="cloud" title={tr("details.online")}>{ui.cfg.glyphs.cloud}</span> {/if}{t.models?.[e.name] ?? e.name}
        </span>
        {#if e.name !== ".."}<button class="more" tabindex="-1" title="{tr('action.action_menu')} ({ui.cfg.actions.action_menu?.[1] ?? ''})" aria-label={tr("action.action_menu")} onclick={(ev) => rowMenu(ev, t, i, onfocus)} ondblclick={(ev) => ev.stopPropagation()}>⋯</button>{/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .grid {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    outline: none;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(112px, 1fr));
    grid-auto-rows: max-content;
    gap: 6px;
    padding: 8px;
  }
  .tile {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 6px;
    border-radius: var(--r);
    cursor: default;
    user-select: none;
    min-width: 0;
  }
  .more {
    position: absolute;
    top: 4px;
    inset-inline-end: 4px;
    padding: 0 6px;
    font: inherit;
    color: var(--panel-fg);
    background: var(--panel-bg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r-sm);
    cursor: pointer;
    visibility: hidden;
  }
  .tile:hover .more,
  .tile.cursor.focused .more {
    visibility: visible;
  }
  .tile:hover {
    background: color-mix(in srgb, var(--cursor-bg) 40%, transparent);
  }
  .thumb {
    display: grid;
    place-items: center;
    width: 100%;
    aspect-ratio: 4 / 3;
    overflow: hidden;
    border-radius: var(--r);
  }
  .thumb img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  .icon {
    font-family: var(--icon-font);
    font-size: 3em;
  }
  .cloud {
    font-family: var(--icon-font);
  }
  .icon.dir {
    color: var(--directory-fg);
  }
  .label {
    width: 100%;
    text-align: center;
    font-size: 0.9em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tag {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    margin-inline-end: 4px;
  }
  .hidden {
    opacity: 0.6;
  }
  /* Pick mode: a file the filter does not take. */
  .dimmed {
    opacity: 0.35;
  }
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
</style>
