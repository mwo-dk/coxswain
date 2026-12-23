<script>
  // A song or video from the app's file protocol (`url`), for the preview and its blocks. Where
  // the web view plays nothing from the app's own addresses (`schemesPlay`: WebKitGTK 2.52 and
  // older), the file is read through that same protocol, with all its checks, into a blob of
  // the page's own, up to `most`; a larger one is said, with its own app a click
  // away. Nothing else here makes a blob a player plays.
  import { onDestroy } from "svelte";
  import { t } from "./i18n.svelte.js";
  import { invoke, size as sizeText, schemesPlay } from "./lib.js";
  import { ui } from "./app.svelte.js";

  /** The most read into memory (`notices::MEDIA_IN_MEMORY`). */
  const most = $derived(ui.cfg?.media_in_memory ?? 0);

  /** `video`: else a song. `size`: the file's bytes, when known. `path`: what *Open in its app*
   *  opens. `onerror`: the player could not play it, or the file could not be read. */
  let { video = false, url, size, path, poster, label, onerror } = $props();

  /** What the player plays: `url`, or the blob read from it; "" while unknown or too large. */
  let src = $state("");
  let big = $state(false);
  let blob = "";
  const drop = () => {
    if (blob) URL.revokeObjectURL(blob);
    blob = "";
  };
  onDestroy(drop);
  $effect(() => {
    const from = url;
    let gone = false;
    src = "";
    big = false;
    schemesPlay().then(async (plays) => {
      if (gone) return;
      if (plays) return (src = from);
      if (size > most) return (big = true);
      try {
        const r = await fetch(from);
        if (!r.ok) throw new Error(String(r.status));
        const bytes = await r.blob();
        if (gone) return;
        drop();
        src = blob = URL.createObjectURL(bytes);
      } catch {
        if (!gone) onerror?.();
      }
    });
    return () => {
      gone = true;
      drop();
    };
  });
</script>

{#if big}
  <p class="more">{t("preview.media_too_big", { max: sizeText(most), size: sizeText(size) })}{#if path} <button class="link" onclick={() => invoke("open_path", { path })}>{t("preview.media_open")}</button>{/if}</p>
{:else if !src}
  <p class="more">{t("preview.reading")}</p>
{:else if video}
  <!-- svelte-ignore a11y_media_has_caption -->
  <video {src} controls preload="metadata" {poster} aria-label={label} {onerror}></video>
{:else}
  <audio {src} controls preload="metadata" aria-label={label} {onerror}></audio>
{/if}

<style>
  video {
    max-width: 100%;
  }
  .more {
    color: var(--hidden-fg);
    font-size: 0.85em;
  }
  .link {
    all: unset;
    cursor: pointer;
    text-decoration: underline;
  }
</style>
