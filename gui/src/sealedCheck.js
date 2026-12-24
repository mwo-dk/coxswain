// The sealed views' self-check, on the app's page (gui/src-tauri/src/sealed_check.rs): only when
// the app runs with COXSWAIN_SEALED_CHECK. It puts the probe, Netron and draw.io each in a sealed
// frame, as the previews do, and hands the results back; the app then exits.
import { listen } from "@tauri-apps/api/event";
import { invoke } from "./lib.js";

/** A frame sandboxed to scripts, as SealedFrame makes it, and its messages. */
function frame(url, onmessage) {
  const f = Object.assign(document.createElement("iframe"), { src: url, sandbox: "allow-scripts", referrerPolicy: "no-referrer" });
  f.style.cssText = "position:fixed;left:0;top:0;width:600px;height:400px;border:0;z-index:9999;background:#fff";
  window.addEventListener("message", (e) => e.source === f.contentWindow && e.data && typeof e.data === "object" && onmessage(e.data, (m) => f.contentWindow.postMessage(m, "*")));
  document.body.append(f);
  return f;
}

/** A plugin's page in a web view of its own, as PluginPage.svelte shows it (plugin_page.rs), and
 *  its messages; `ended` when its watchdog ended it. One at a time: a new one ends the last. */
async function pluginPage(view, onmessage, ended) {
  let page = 0;
  const early = [];
  const heard = await listen("plugin-page", ({ payload: p }) => {
    if (page === 0) return void early.push(p);
    if (p.page !== page) return;
    if (p.kind === "message") onmessage(p.data, (m) => invoke("plugin_page_reply", { page, message: m }));
    else if (p.kind === "stopped") ended?.(p);
  });
  page = await invoke("plugin_page_show", { token: view.token, url: view.url, place: { x: 0, y: 0, w: 600, h: 400, shown: true } });
  for (const p of early.splice(0)) if (p.page === page && p.kind === "message") onmessage(p.data, (m) => invoke("plugin_page_reply", { page, message: m }));
  return { page, stop: () => (heard(), invoke("plugin_page_stop", { page })) };
}

/** The probe's view: a plugin page's (`child`) or a frame. */
const shown = (child, view, onmessage) => (child ? pluginPage(view, onmessage) : Promise.resolve(frame(view.url, onmessage)));

/** Waits for `test` to give a result, at most `ms`. */
const within = (ms, test) => Promise.race([new Promise(test), new Promise((ok) => setTimeout(() => ok("timed out"), ms))]);

/** The probe in the sealed view `view` (a plugin page's with `child`, else a frame), and what it
 *  reported. */
async function probe(plan, view, child) {
  let step = "loading";
  const said = await within(180000, (ok) => {
    shown(child, view, (m, reply) => {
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
    report.probe = await probe(plan, plan.probe, false);
    // The probe's last act is to leave for the listener's page: give it the time to try.
    await new Promise((ok) => setTimeout(ok, 1500));
    // Where plugins' pages get views, the probe in one of those too, and plugins' pages that go
    // wrong: in the whole check and its `probe` and `escapes` groups.
    const plugins = plan.child && (!plan.group || ["probe", "escapes"].includes(plan.group));
    if (plugins) {
      report.probe_view = await probe(plan, plan.plugin_pages.probe, true);
      await new Promise((ok) => setTimeout(ok, 1500));
    }
    // Views that leave for a data: and a blob: document of their own making: two in frames, and
    // where plugins' pages get views two in those, one after the other (one shows at a time).
    for (const [i, view] of plan.escapes.entries()) {
      let sent = false;
      const child = i >= 2;
      if (child && !plugins) continue;
      await shown(child, view, (m, reply) => {
        if (m.probe === "ready" && !sent) (sent = true), reply({ escape: { port: plan.port, to: ["data", "blob"][i % 2] } });
      });
      if (child) await new Promise((ok) => setTimeout(ok, 3000));
    }
    await new Promise((ok) => setTimeout(ok, 3000));
    if (plugins) report.plugin_pages = await pluginPages(plan.plugin_pages);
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

const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
/** `p`'s result, or `or` after `ms`. */
const atMost = (p, ms, or) => Promise.race([p, wait(ms).then(() => or)]);

/** A plugin's page that goes wrong (plugin_page.rs): `loop` loops once it has said so, `loop_now`
 *  before it answered anything, `flood` sends 1 MiB messages as fast as it can, `flood_small` one-letter ones. The app's page
 *  must keep answering while it does, it must be ended, WebKit must say its process is gone, and
 *  no view may be left. */
async function endsBadly(view, says) {
  const out = { answered: false, ended: false, killed: false };
  try {
    const before = (await invoke("sealed_check_plugin_pages")).killed;
    let started, ended;
    const go = new Promise((ok) => (started = ok));
    const gone = new Promise((ok) => (ended = ok));
    await pluginPage(view, (m) => m?.check === "started" && started(), ended);
    out.started = await atMost(go.then(() => true), 30000, false);
    // A page that loops at once may never get its first word out; it is ended all the same.
    if (says && !out.started) return out;
    await wait(1500);
    // Timers and the app's calls still run here while it goes wrong (it may have ended already).
    out.answered = await atMost(wait(0).then(() => invoke("sealed_check_plugin_pages")).then((n) => typeof n.open === "number"), 10000, false);
    const t0 = Date.now();
    out.ended = await atMost(gone.then((p) => ((out.stole = p?.stole === true), true)), 60000, false);
    // For the reader: a flood ended by its limits goes within a few seconds, a loop by the
    // watchdog's ten.
    out.ms = Date.now() - t0;
    for (let i = 0; i < 50; i++) {
      const n = await invoke("sealed_check_plugin_pages");
      out.left = n.open;
      out.killed = n.killed > before;
      if (out.killed && out.left === 0) break;
      await wait(200);
    }
  } catch (err) {
    out.error = String(err?.message ?? err);
  }
  return out;
}

/** A page that listens to keys: it must hear none while it does not hold the keys, and hear them
 *  when it does (the control, without which hearing nothing proves nothing). */
async function keysHeard(view) {
  const out = { unheld: [], held: [], app: [] };
  // The app's keys pressed in the page come to the app, not to the page (`plugin_page`).
  const keys = await listen("plugin-page", ({ payload: p }) => p?.kind === "key" && out.app.push(p.key?.key));
  try {
    let into = out.unheld;
    let started;
    const go = new Promise((ok) => (started = ok));
    const { page, stop } = await pluginPage(view, (m) => (m?.check === "started" ? started() : typeof m?.heard === "string" && into.push(m.heard)));
    if (!(await atMost(go.then(() => true), 30000, false))) return (out.error = "never started"), out;
    await invoke("sealed_check_keys", { page, held: false });
    await wait(1500);
    into = out.held;
    await invoke("sealed_check_keys", { page, held: true });
    await wait(1500);
    await stop();
  } catch (err) {
    out.error = String(err?.message ?? err);
  }
  keys();
  return out;
}

/** A page whose script takes the focus again and again, never given the keys: it must never hold
 *  them (`held` stays empty). Were it to get the focus, it would be given it back and closed. */
async function neverStole(view) {
  const out = { held: [], stole: false };
  const said = await listen("plugin-page", ({ payload: p }) => {
    if (p?.kind === "held" && p.held) out.held.push(p.page);
    if (p?.kind === "stopped" && p.stole) out.stole = true;
  });
  try {
    let started;
    const go = new Promise((ok) => (started = ok));
    const { stop } = await pluginPage(view, (m) => m?.check === "started" && started());
    out.started = await atMost(go.then(() => true), 30000, false);
    await wait(3000);
    await stop();
  } catch (err) {
    out.error = String(err?.message ?? err);
  }
  said();
  return out;
}

async function pluginPages(views) {
  const out = {};
  out.keys = await keysHeard(views.keys);
  out.steal = await neverStole(views.steal);
  for (const [name, says] of [["loop", true], ["loop_now", false], ["flood", true], ["flood_small", true]]) out[name] = await endsBadly(views[name], says);
  return out;
}
