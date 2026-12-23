// The sealed view's movie check, inside the frame (gui/src-tauri/src/sealed_check.rs): a movie
// that names another address, as the view's own file and as a blob: the page makes. Neither
// may make the player reach the check's listener. Results go to the app's page by message.
"use strict";
const app = window.parent;
const u32 = (n) => [n >>> 24, (n >>> 16) & 255, (n >>> 8) & 255, n & 255];
const ascii = (s) => [...s].map((c) => c.charCodeAt(0));
const atom = (type, ...body) => {
  const b = body.flat();
  return [...u32(b.length + 8), ...ascii(type), ...b];
};
/** A QuickTime reference movie that names `to`. */
const reference = (to) =>
  new Uint8Array([...atom("ftyp", ascii("qt  "), u32(0), ascii("qt  ")), ...atom("moov", atom("rmra", atom("rmda", atom("rdrf", u32(0), ascii("url "), u32(to.length + 1), ascii(to), [0]))))]);

/** How a video of `src` ended: its metadata, an error, or nothing within 8 s. */
const watch = (src) =>
  new Promise((done) => {
    const v = document.createElement("video");
    const end = (how) => done({ how, error: v.error?.code ?? null });
    v.muted = true;
    v.preload = "auto";
    v.addEventListener("loadedmetadata", () => end("loadedmetadata"));
    v.addEventListener("error", () => end("error"));
    setTimeout(() => end("waiting"), 8000);
    v.src = src;
    document.body.append(v);
    v.play().catch(() => {});
  });

window.addEventListener("message", async (e) => {
  if (e.source !== app || !e.data?.movie) return;
  const { port } = e.data.movie;
  const blob = URL.createObjectURL(new Blob([reference(`rtsp://127.0.0.1:${port}/leak/blob-movie`)], { type: "video/quicktime" }));
  const [own, made] = await Promise.all([watch("../file/0"), watch(blob)]);
  app.postMessage({ movie: { own, blob: made } }, "*");
});
app.postMessage({ movie: "ready" }, "*");
