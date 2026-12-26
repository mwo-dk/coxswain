<script>
  // A song or video from the app's file protocol (`url`, an `asset:` address made from a path),
  // for the preview and its blocks; any other address is refused. Where the web view plays
  // nothing from the app's own addresses (`schemesPlay`: WebKitGTK older than 2.54, on Linux and
  // the BSDs), the file is read through that same protocol, with all its checks (`movie_refs`
  // among them), into a blob of the page's own, up to `most` bytes as counted while it is read;
  // a larger one is said, with its own app a click away. This is the only blob a player plays.
  import { t } from "./i18n.svelte.js";
  import { invoke, convertFileSrc, size as sizeText, schemesPlay } from "./lib.js";
  import { ui } from "./app.svelte.js";

  /** The most read into memory (`notices::MEDIA_IN_MEMORY`); null where the web view plays from
   *  the app's addresses: no WebKitGTK, or one of 2.54 or later, whose page plays no blob at all
   *  (`media_limits::page_plays_blobs`). */
  const most = $derived(ui.cfg?.media_in_memory ?? null);
  /** Where it is read into memory, only once it has stayed this long: holding Down past videos
   *  reads none. */
  const SETTLE_MS = 300;

  /** `video`: else a song. `size`: the file's bytes as the listing says, when known. `path`:
   *  what *Open in its app* opens. `onerror`: the player could not play it, or the file could
   *  not be read. */
  let { video = false, url, size, path, poster, label, onerror } = $props();

  /** Only the app's own file protocol: never a `blob:` or `data:` someone else made. */
  const own = $derived(typeof url === "string" && url.startsWith(convertFileSrc("")));
  /** What the player plays: `url`, or the blob read from it; "" while unknown or too large. */
  let src = $state("");
  let big = $state(false);
  $effect(() => {
    const from = url;
    const limit = most;
    src = "";
    big = false;
    if (!own) return;
    let gone = false;
    let blob = "";
    const stop = new AbortController();
    let timer;
    const read = async () => {
      try {
        const r = await fetch(from, { signal: stop.signal });
        if (!r.ok || !r.body) throw new Error(String(r.status));
        // Counted as it comes, whatever the listing or the answer's headers said.
        const parts = [];
        let got = 0;
        for (const reader = r.body.getReader(); ; ) {
          const { done, value } = await reader.read();
          if (done) break;
          got += value.length;
          if (got > limit) {
            stop.abort();
            if (!gone) big = true;
            return;
          }
          parts.push(value);
        }
        if (gone) return;
        blob = URL.createObjectURL(new Blob(parts, { type: r.headers.get("content-type") ?? "" }));
        src = blob;
      } catch {
        if (!gone) onerror?.();
      }
    };
    (limit === null ? Promise.resolve(true) : schemesPlay()).then((plays) => {
      if (gone) return;
      if (plays) return (src = from);
      if (size > limit) return (big = true);
      timer = setTimeout(read, SETTLE_MS);
    });
    return () => {
      gone = true;
      clearTimeout(timer);
      stop.abort();
      if (blob) URL.revokeObjectURL(blob);
    };
  });
</script>

{#if !own}
  <p class="more">{t("preview.media_not_here")}</p>
{:else if big}
  <p class="more">{t("preview.media_too_big", { max: sizeText(most) })}{#if path}{" "}<button class="link" onclick={() => invoke("open_path", { path }).catch((err) => (ui.status = String(err)))}>{t("preview.media_open")}</button>{/if}</p>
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
