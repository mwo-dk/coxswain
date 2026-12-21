<script>
  // A sealed web view (docs/plugins/interactive.md, "Two kinds of view, negotiated"): a built-in
  // viewer's own page (Netron, draw.io) in a frame sandboxed to scripts alone, served by the
  // app's `sealed:` protocol at addresses of its session only (gui/src-tauri/src/sealed.rs). The
  // frame has no origin, so no storage, no reach into this page and none of the app's calls; its
  // policy lets it load and fetch from its session alone, so nothing it reads leaves the machine.
  // Its one other way out is a message, which reaches `onmessage` here, with `reply` to answer it.
  import { onMount } from "svelte";
  import { invoke } from "./lib.js";

  /** `viewer`: a built-in viewer opened here by name ("drawio", `sealed_open`); `open`: instead,
   *  how a preview session's `web` block opens it (the documents' viewer, `preview_web`); or
   *  `opened`, the `{ token, url }` of a session's `web` view opened with it (Netron), which closes
   *  with its session. `onmessage(data, reply)`: a message from the frame. `failed(error)`: the view
   *  did not open. `light`: the frame draws in a light colour scheme whatever the theme (a web
   *  page, which expects a white page under it). */
  let { viewer = null, open = null, opened = null, title, onmessage, failed, light = false, token = $bindable(null) } = $props();

  let frame = $state();
  let url = $state("");
  /** The frame draws light or dark as its colour scheme says: the theme's. */
  const theme = getComputedStyle(document.documentElement).colorScheme.includes("dark") ? "dark" : "light";
  const scheme = $derived(light ? "light" : theme);

  // One session for the life of the frame: a new file is a new frame ({#key} at the caller).
  onMount(() => {
    if (opened) {
      token = opened.token;
      url = opened.url;
      return;
    }
    let closed = false;
    (open ? open() : invoke("sealed_open", { viewer })).then(
      (o) => {
        if (closed) return void invoke("sealed_close", { token: o.token });
        token = o.token;
        url = o.url;
      },
      (err) => failed?.(String(err?.message ?? err)),
    );
    return () => {
      closed = true;
      if (token) invoke("sealed_close", { token });
    };
  });

  const reply = (message, transfer) => frame?.contentWindow?.postMessage(message, "*", transfer);

  function onwindowmessage(e) {
    if (!frame || e.source !== frame.contentWindow || !e.data || typeof e.data !== "object") return;
    onmessage?.(e.data, reply);
  }
</script>

<svelte:window onmessage={onwindowmessage} />

{#if url}
  <iframe bind:this={frame} style:color-scheme={scheme} sandbox="allow-scripts" referrerpolicy="no-referrer" src={url} {title}></iframe>
{/if}

<style>
  iframe {
    width: 100%;
    height: 100%;
    border: 0;
    display: block;
  }
</style>
