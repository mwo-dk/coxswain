<script>
  // A preview in blocks in a window of its own: a games file opened with Open games (Alt+K) or
  // ⤢ on its preview, a game Find this position found in another file, and the BOM's and
  // provenance's ⤢. The session is opened here through the one door (`preview_open`, at `state`
  // when given), drawn by Blocks.svelte and closed with the window.
  import { untrack } from "svelte";
  import { invoke, basename } from "./lib.js";
  import { ui, otherTab } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";
  import Blocks from "./Blocks.svelte";

  /** `any` or `kind`: the file's kind (`viewers::detect_any`), games when neither is given;
   *  `at`: the place to open at (a game). */
  let { path, any = null, kind = null, at = null } = $props();
  const k = $derived(any ?? kind ?? "chess");
  const games = $derived(k === "chess");
  let opened = $state(null);
  let error = $state("");
  let width = $state(0);
  let height = $state(0);
  /** Asked again after a password was given. */
  let tries = $state(0);

  /** The pane has its size: the session opens once, at the size it had then (a hint only); a
   *  resize after that keeps the game, the review and the filters. */
  const sized = $derived(width > 0);
  $effect(() => {
    void tries;
    if (!sized) return;
    const size = untrack(() => ({ width: Math.round(width), height: Math.round(height) }));
    const beside = untrack(() => (ui.dual ? (otherTab()?.dir ?? null) : null));
    const kindNow = untrack(() => k);
    let gone = false;
    invoke("preview_open", { path, kind: kindNow, ...size, state: at, beside }).then(
      (o) => {
        if (gone) return o.id && invoke("preview_close", { id: o.id });
        // Games that turned out to be none (their text, not a board): said, and the window stays empty.
        if (o.text && kindNow === "chess") {
          invoke("preview_close", { id: o.id });
          error = t("chess.not_chess");
        } else opened = { path, kind: kindNow, ...o };
      },
      (e) => !gone && (error = String(e)),
    );
    return () => (gone = true);
  });

  /** The archive the games are read out of wants a password: asked, then the file read again. */
  async function unlock(archived) {
    const feature = ui.modal?.feature;
    const again = await invoke("archive_has_password", { path: archived }).catch(() => false);
    ui.modal = {
      kind: "input",
      feature: "archive_passwords",
      secret: true,
      title: t("archive.locked_title"),
      label: t(again ? "archive.locked_again" : "archive.locked_label"),
      value: "",
      ok: t("verb.unlock"),
      run: (password) => invoke("archive_password", { path: archived, password }).then(() => (ui.modal = { kind: "blocks", path, any, file: kind, state: at, feature })),
    };
  }
</script>

<div class="window" role="dialog" aria-modal="true" aria-label={basename(path)}>
  <header class="top">
    <h2>{games ? "♞ " : ""}{basename(path)}</h2>
    <button class="x" title={t(games ? "chess.close" : "common.close")} onclick={() => (ui.modal = null)}>×</button>
  </header>
  <div class="body" bind:clientWidth={width} bind:clientHeight={height}>
    {#if opened}
      {#key opened.id}<Blocks {opened} onlocked={unlock} title={basename(path)} grab />{/key}
    {:else if error}
      <p class="note">{error}</p>
    {/if}
  </div>
</div>

<style>
  .window {
    position: fixed;
    inset: 4vh 4vw;
    z-index: 11;
    display: flex;
    flex-direction: column;
    background: var(--dialog-bg);
    color: var(--dialog-fg);
    --alert-fg: var(--dialog-alert-fg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow);
  }
  .top {
    display: flex;
    align-items: center;
    padding: 10px 16px;
    border-bottom: 1px solid var(--border-fg);
  }
  h2 {
    margin: 0;
    flex: 1;
    font-size: 1.05em;
  }
  .x {
    font-size: 1.3em;
    padding: 0 6px;
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow: hidden;
    padding: 0 16px 8px;
    display: flex;
    flex-direction: column;
  }
  .note {
    margin: 8px 0;
    color: var(--git-conflict-fg, #e53935);
  }
</style>
