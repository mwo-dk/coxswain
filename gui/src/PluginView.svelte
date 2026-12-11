<script>
  // A file shown through the plugin that claims it (#1199): its typed result drawn with the
  // app's own views. Everything a plugin returns is shown as text (control characters and
  // direction overrides replaced in the core); a picture, a PNG, only as an <img>.
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";

  let { path } = $props();
  let shown = $state(null);
  let error = $state("");
  let at = $state(0);
  $effect(() => {
    const p = path;
    shown = null;
    error = "";
    at = 0;
    // The cursor running over files starts nothing: only where it stops (150 ms). The core runs
    // a plugin only for the file asked for last ("stale" for the others).
    let gone = false;
    const wait = setTimeout(() => {
      invoke("plugin_preview", { path: p }).then(
        (v) => !gone && (shown = v),
        (e) => !gone && String(e) !== "stale" && (error = String(e)),
      );
    }, 150);
    return () => {
      gone = true;
      clearTimeout(wait);
    };
  });
  const game = $derived(shown?.content?.kind === "game" ? shown.content : null);
  /** A position's squares, sent as base64 bytes. */
  const squares = (b) => Array.from(atob(b.squares), (c) => c.charCodeAt(0));
  const step = (to) => game && (at = Math.max(0, Math.min(game.positions.length - 1, to)));
  function key(e) {
    if (!game) return;
    const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: game.positions.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    step(to);
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div class="plugin" role="region" aria-label={shown?.title ?? path} tabindex="0" onkeydown={key}>
  {#if error}
    <p class="err">{error}</p>
  {:else if !shown}
    <p class="hint">{t("plugins.reading")}</p>
  {:else}
    <p class="by hint">{t("plugins.shown_by", { name: shown.plugin, version: shown.version })}</p>
    <h4>{shown.title}</h4>
    {@const c = shown.content}
    {#if c.kind === "text"}
      <pre>{c.text}</pre>
      {#if c.more}<p class="hint">{t("plugins.more", { n: c.more })}</p>{/if}
    {:else if c.kind === "table"}
      <table>
        <thead><tr>{#each c.columns as h, i (i)}<th>{h}</th>{/each}{#if c.more_columns}<th class="hint">{t("plugins.more_columns", { n: c.more_columns })}</th>{/if}</tr></thead>
        <tbody>{#each c.rows as r, i (i)}<tr>{#each r as cell, j (j)}<td>{cell}</td>{/each}</tr>{/each}</tbody>
      </table>
      {#if c.total > c.rows.length}<p class="hint">{t("plugins.rows_of", { shown: c.rows.length, total: c.total })}</p>{/if}
    {:else if c.kind === "tree"}
      <ul class="tree">{#each c.nodes as n, i (i)}<li style:padding-left="{Math.min(n.depth, 64) * 1.2}em">{n.label}{#if n.detail}<span class="hint"> {n.detail}</span>{/if}</li>{/each}</ul>
      {#if c.more}<p class="hint">{t("plugins.more", { n: c.more })}</p>{/if}
    {:else if c.kind === "picture"}
      {#if c.too_large}<p class="hint">{t("plugins.picture_too_large", { size: c.too_large })}</p><p>{c.alt}</p>{:else}<img src={c.url} alt={c.alt} decoding="async" />{/if}
    {:else if c.kind === "game"}
      {#if c.fields.length}<dl>{#each c.fields as [k, v], i (i)}<dt>{k}</dt><dd>{v}</dd>{/each}</dl>{/if}
      {@const b = c.positions[at]}
      <div class="board" style:grid-template-columns="repeat({b.files}, 2.2em)" role="grid" aria-label={at ? `${at}. ${c.moves[at - 1] ?? ""}` : t("plugins.game_start")}>
        {#each squares(b) as s, i (i)}<span class="sq" class:dark={(Math.floor(i / b.files) + (i % b.files)) % 2 === 1}>{s ? c.pieces[s - 1] : ""}</span>{/each}
      </div>
      <div class="buttons">
        <button title="{t('action.home')} (Home)" aria-label={t("action.home")} onclick={() => step(0)}>⏮</button>
        <button title="{t('editor.previous')} (←)" aria-label={t("editor.previous")} onclick={() => step(at - 1)}>◀</button>
        <span>{at ? `${at}. ${c.moves[at - 1] ?? ""}` : t("plugins.game_start")}</span>
        <button title="{t('editor.next')} (→)" aria-label={t("editor.next")} onclick={() => step(at + 1)}>▶</button>
        <button title="{t('action.end')} (End)" aria-label={t("action.end")} onclick={() => step(c.positions.length - 1)}>⏭</button>
      </div>
      <p class="hint">{t("plugins.game_keys")}</p>
      <ol class="moves">{#each c.moves as m, i (i)}<li><button class="link" class:on={at === i + 1} onclick={() => step(i + 1)}>{m}</button></li>{/each}</ol>
      {#if c.moves_total > c.moves.length}<p class="hint">{t("plugins.more", { n: c.moves_total - c.moves.length })}</p>{/if}
    {/if}
  {/if}
</div>

<style>
  .plugin { padding: 0.5em; overflow: auto; height: 100%; box-sizing: border-box; outline: none; }
  .err { color: var(--err, #c33); }
  pre { white-space: pre-wrap; margin: 0; font-family: var(--mono, monospace); }
  table { border-collapse: collapse; font-size: 0.9em; }
  th, td { border: 1px solid var(--line, #8884); padding: 0.15em 0.4em; text-align: left; white-space: pre; max-width: 30em; overflow: hidden; text-overflow: ellipsis; }
  .tree { list-style: none; margin: 0; padding: 0; }
  img { max-width: 100%; height: auto; }
  .board { display: grid; width: max-content; border: 1px solid var(--line, #8888); }
  .sq { width: 2.2em; height: 2.2em; display: flex; align-items: center; justify-content: center; font-size: 0.8em; overflow: hidden; }
  .sq.dark { background: color-mix(in srgb, currentColor 15%, transparent); }
  .buttons { display: flex; gap: 0.4em; align-items: center; margin: 0.4em 0; }
  .moves { columns: 3; font-size: 0.9em; }
  .moves .on { font-weight: bold; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 0 0.8em; margin: 0 0 0.5em; }
  dt { opacity: 0.7; }
  dd { margin: 0; }
</style>
