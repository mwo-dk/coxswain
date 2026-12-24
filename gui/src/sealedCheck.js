// The sealed views' self-check, on the app's page (gui/src-tauri/src/sealed_check.rs): only when
// the app runs with COXSWAIN_SEALED_CHECK. It puts the probe, Netron and draw.io each in a sealed
// frame, as the previews do, and hands the results back; the app then exits.
import { invoke } from "./lib.js";

/** A frame sandboxed to scripts, as SealedFrame makes it, and its messages. */
function frame(url, onmessage) {
  const f = Object.assign(document.createElement("iframe"), { src: url, sandbox: "allow-scripts", referrerPolicy: "no-referrer" });
  f.style.cssText = "position:fixed;left:0;top:0;width:600px;height:400px;border:0;z-index:9999;background:#fff";
  window.addEventListener("message", (e) => e.source === f.contentWindow && e.data && typeof e.data === "object" && onmessage(e.data, (m) => f.contentWindow.postMessage(m, "*")));
  document.body.append(f);
  return f;
}

/** Waits for `test` to give a result, at most `ms`. */
const within = (ms, test) => Promise.race([new Promise(test), new Promise((ok) => setTimeout(() => ok("timed out"), ms))]);

/** The probe in its sealed view, and what it reported. */
async function probe(plan) {
  let step = "loading";
  const said = await within(180000, (ok) => {
    frame(plan.probe, (m, reply) => {
      if (m.probe === "ready") reply({ plan: { port: plan.port, other: plan.other, secret: plan.secret, skipWebrtc: plan.skip_webrtc, group: plan.group, mediaWait: plan.mediaWait } });
      else if (m.probe === "at") step = m.step;
      else if (m.probe && typeof m.probe === "object") ok(m.probe);
    });
  });
  return said === "timed out" ? `timed out at ${step}` : said;
}

export async function run(plan) {
  /** What to close once every viewer has reported. */
  const closing = [];
  const report = { engine: navigator.userAgent };
  // One part alone (`COXSWAIN_SEALED_CHECK_GROUP`), each in a process of its own, so that a
  // player that hangs cannot take the other parts with it: `viewers`, `movies`, or the probe
  // (`probe`, or one group of its media).
  const movieParts = ["main", "frame", "docs"];
  const part = (name) =>
    !plan.group ||
    plan.group === name ||
    (name === "probe" && !["viewers", "movies", ...movieParts].includes(plan.group)) ||
    (movieParts.includes(name) && plan.group === "movies");
  // macOS: plugins get no sealed web view there (WKWebView lets a page's preconnect and WebRTC
  // out), so the probe, which stands for a plugin's page, does not run; the built-ins do.
  if (plan.probe && part("probe")) {
    report.probe = await probe(plan);
    // The probe's last act is to leave for the listener's page: give it the time to try.
    await new Promise((ok) => setTimeout(ok, 1500));
    // Views that leave for a data: and a blob: document of their own making.
    plan.escapes.forEach((url, i) => {
      let sent = false;
      frame(url, (m, reply) => {
        if (m.probe === "ready" && !sent) (sent = true), reply({ escape: { port: plan.port, to: ["data", "blob"][i] } });
      });
    });
    await new Promise((ok) => setTimeout(ok, 3000));
  } else if (!plan.probe) report.probe = "not run: plugins get no sealed web view on macOS";
  if (!part("viewers")) {
    await movies(plan, report, closing, part);
    for (const close of closing) await close().catch(() => {});
    await invoke("sealed_check_done", { report });
    return;
  }
  for (const [viewer, path, start] of [
    ["netron", plan.model, (reply) => reply({ open: "tiny.onnx", file: 0 })],
    ["drawio", null, (reply) => reply({ xml: plan.drawio })],
  ]) {
    report[viewer] = await within(60000, async (ok) => {
      try {
        // Netron as the previews open it: a model's preview session, its web view.
        const opened = path && (await invoke("preview_open", { path, kind: "netron" }));
        if (opened && !opened.web?.url) throw new Error(opened.web?.error ?? `arm ${opened.arm}`);
        const { token, url } = opened ? opened.web : await invoke("sealed_open", { viewer });
        // The session (and its sealed view) closes once the report is in.
        if (opened) closing.push(() => invoke("preview_close", { id: opened.id }));
        const f = frame(url, (m, reply) => {
          if (!m[viewer]) return;
          if (m.ready) start(reply);
          else if (m.shown) ok("shown");
          else if (typeof m.error === "string") ok(`error: ${m.error}`);
        });
        f.dataset.token = token;
      } catch (err) {
        ok(`error: ${err?.message ?? err}`);
      }
    });
  }
  await movies(plan, report, closing, part);
  for (const close of closing) await close().catch(() => {});
  if (plan.page) report.page = await pageScripts(plan);
  await invoke("sealed_check_done", { report });
}

/** Movies that name an address on the listener, which the app checks heard nothing: those the
 *  app's page plays as a preview does (`main`, with the files that must play, and all of them
 *  again as they play from memory), the sealed view's own file and a blob: it makes (`frame`),
 *  and one beside a document the documents' viewer shows (`docs`). */
async function movies(plan, report, closing, part) {
  const watch = (src) =>
    within(10000, (ok) => {
      const v = Object.assign(document.createElement("video"), { muted: true, preload: "metadata" });
      v.style.cssText = "position:fixed;right:0;bottom:0;width:8px;height:8px";
      v.onloadedmetadata = () => ok("loadedmetadata");
      v.onerror = () => ok(`error ${v.error?.code}`);
      if (!(src instanceof Blob)) v.src = src;
      else
        try {
          v.srcObject = src;
        } catch {
          return ok("not taken");
        }
      document.body.append(v);
    });
  if (part("main")) report.main_movies = Object.fromEntries(await Promise.all(plan.main_movies.map(async (u) => [decodeURIComponent(u.split("/").pop()), await watch(u)])));
  if (plan.movie && part("frame"))
    report.movie = await within(20000, (ok) =>
      frame(plan.movie, (m, reply) => {
        if (m.movie === "ready") reply({ movie: { port: plan.port } });
        else if (m.movie && typeof m.movie === "object") ok(m.movie);
      }),
    );
  if (plan.docs && part("docs"))
    report.docs = await within(60000, async (ok) => {
      try {
        // As DocsFrame opens it: the document's preview session, its web block (`WEB`, 2).
        const opened = await invoke("preview_open", { path: plan.docs, kind: "markdown" });
        closing.push(() => invoke("preview_close", { id: opened.id }));
        const { token, url } = await invoke("preview_web", { id: opened.id, block: 2 });
        frame(url, (m, reply) => {
          if (!m.docs) return;
          if (m.ready) reply({ theme: {}, dark: false, texts: {} });
          else if (typeof m.fetch === "string") invoke("sealed_beside", { token, name: m.fetch }).then((file) => reply({ id: m.id, file }), (err) => reply({ id: m.id, error: String(err) }));
          // The video beside it gets the time to try.
          else if (m.shown) setTimeout(() => ok("shown"), 8000);
          else if (typeof m.error === "string") ok(`error: ${m.error}`);
        });
      } catch (err) {
        ok(`error: ${err?.message ?? err}`);
      }
    });
  if (!part("main")) return;
  report.plays = Object.fromEntries(await Promise.all(plan.plays.map(async (u) => [decodeURIComponent(u.split("/").pop()), await watch(u)])));
  // As a WebKitGTK older than 2.54 plays them (`Media.svelte`): read through the app's file
  // protocol, which must refuse each movie that names an address (on every system); where the
  // page plays a blob, into a blob of the page's own, which must still play the files that must
  // play; and blobs the page makes of the same movies itself, past that check, which only
  // GStreamer's list of plugins holds.
  const fromMemory = async (u) => {
    try {
      const r = await fetch(u);
      if (!r.ok) return `refused ${r.status}`;
      return await watch(URL.createObjectURL(await r.blob()));
    } catch (err) {
      return `error: ${err?.message ?? err}`;
    }
  };
  // A file that must play, as a blob the page made: by its address (`src`), which the element
  // checks against media-src, and as the video's object (`srcObject`), which only the fetch of
  // it is checked for. Each must be refused by the policy, named in a violation, and never play;
  // a web view that takes no Blob as an object ("not taken") makes no player of it.
  const blobRefused = async (u) => {
    const r = await fetch(u).catch(() => null);
    if (!r?.ok) return { src: `not read: ${r?.status}`, object: `not read: ${r?.status}` };
    const bytes = await r.blob();
    const one = async (how) => {
      let named = false;
      const seen = (e) => (named ||= String(e.blockedURI).startsWith("blob"));
      document.addEventListener("securitypolicyviolation", seen);
      try {
        let got;
        if (how === "src") {
          const blob = URL.createObjectURL(bytes);
          got = await watch(blob);
          URL.revokeObjectURL(blob);
        } else {
          got = await watch(bytes);
        }
        if (got === "not taken") return got;
        // The report of the violation is a task of its own, queued with the error.
        await new Promise((done) => setTimeout(done, 200));
        return named && got !== "loadedmetadata" ? "refused" : `${got}${named ? "" : "; no policy named it"}`;
      } catch (err) {
        return `error: ${err?.message ?? err}`;
      } finally {
        document.removeEventListener("securitypolicyviolation", seen);
      }
    };
    return { src: await one("src"), object: await one("object") };
  };
  const named = (urls, f) => Promise.all(urls.map(async (u) => [decodeURIComponent(u.split("/").pop()), await f(u)])).then(Object.fromEntries);
  report.main_from_memory = await named(plan.main_movies, fromMemory);
  if (!plan.pageBlobs) {
    // The page plays no blob here (`media_limits::page_plays_blobs`): the sound that must play,
    // as a blob, must be refused by the policy.
    report.blob_refused = await blobRefused(plan.tone);
    return;
  }
  report.plays_from_memory = await named(plan.plays, fromMemory);
  report.main_blobs = Object.fromEntries(await Promise.all(plan.main_blobs.map(async ([name, type, bytes]) => [`${name} ${type || "untyped"}`, await watch(URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type })))])));
}

/** The titles the check's pages with scripts gave themselves, until one passes `test` (at most `ms`). */
async function titled(test, ms) {
  const end = Date.now() + ms;
  for (;;) {
    const titles = await invoke("sealed_check_titles");
    const hit = titles.find(test);
    if (hit || Date.now() > end) return hit ?? null;
    await new Promise((ok) => setTimeout(ok, 200));
  }
}

/** *Run this page's scripts* (gui/src-tauri/src/page_scripts.rs): the check's page in its own
 *  window, reporting by its title what it was refused; then a page that loops for ever, while
 *  this page must keep answering. */
async function pageScripts(plan) {
  const out = {};
  try {
    out.opened = await invoke("page_scripts", { path: plan.page });
    const said = await titled((t) => t.startsWith("probe:{"), 60000);
    out.refused = said ? JSON.parse(said.slice(6)) : "no report";
    out.stayed = !!(await titled((t) => t === "probe:still-here", 15000));
    // Another page replaces it, and loops for ever once it has said so.
    await invoke("page_scripts", { path: plan.page_loop });
    if (!(await titled((t) => t === "loop:started", 30000))) out.loop = "the loop never started";
    else {
      await new Promise((ok) => setTimeout(ok, 1500));
      // Timers and the app's calls still run here while it loops.
      const answered = await Promise.race([
        new Promise((ok) => setTimeout(ok, 0)).then(() => invoke("page_scripts_running")).then((p) => p === plan.page_loop),
        new Promise((ok) => setTimeout(() => ok(false), 10000)),
      ]);
      out.loop = answered ? "the app answered" : "the app did not answer";
    }
    out.stopped = await invoke("page_scripts_stop");
    // Two starts at once (a key held, a double click), of the same page and of two: one window
    // at most, and none once stopped.
    // The same page twice: one start, then its stop, one after the other.
    await Promise.all([invoke("page_scripts", { path: plan.page }), invoke("page_scripts", { path: plan.page })]);
    out.same_twice = await invoke("page_scripts_running");
    await Promise.all([invoke("page_scripts", { path: plan.page }), invoke("page_scripts", { path: plan.page_loop })]);
    out.at_most_one = await invoke("sealed_check_page_windows");
    await invoke("page_scripts_stop");
    const end = Date.now() + 10000;
    while ((out.left_after_stop = await invoke("sealed_check_page_windows")) > 0 && Date.now() < end) await new Promise((ok) => setTimeout(ok, 200));
  } catch (err) {
    out.error = String(err?.message ?? err);
  }
  return out;
}
