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
    else if (p.kind === "stopped") ended?.();
  });
  page = await invoke("plugin_page_show", { token: view.token, url: view.url, place: { x: 0, y: 0, w: 600, h: 400, shown: true } });
  for (const p of early.splice(0)) if (p.page === page && p.kind === "message") onmessage(p.data, (m) => invoke("plugin_page_reply", { page, message: m }));
  return { page, stop: () => (heard(), invoke("plugin_page_stop", { page })) };
}

/** The probe's view, as plugins' pages are shown here. */
const shown = (plan, view, onmessage) => (plan.child ? pluginPage(view, onmessage) : Promise.resolve(frame(view.url, onmessage)));

/** Waits for `test` to give a result, at most `ms`. */
const within = (ms, test) => Promise.race([new Promise(test), new Promise((ok) => setTimeout(() => ok("timed out"), ms))]);

export async function run(plan) {
  /** What to close once every viewer has reported. */
  const closing = [];
  const report = { engine: navigator.userAgent };
  // macOS: plugins get no sealed web view there (WKWebView lets a page's preconnect and WebRTC
  // out), so the probe, which stands for a plugin's page, does not run; the built-ins do.
  if (plan.probe) {
    let step = "loading";
    report.probe = await within(180000, (ok) => {
      shown(plan, plan.probe, (m, reply) => {
        if (m.probe === "ready") reply({ plan: { port: plan.port, other: plan.other, secret: plan.secret, skipWebrtc: plan.skip_webrtc } });
        else if (m.probe === "at") step = m.step;
        else if (m.probe && typeof m.probe === "object") ok(m.probe);
      });
    });
    if (report.probe === "timed out") report.probe = `timed out at ${step}`;
    // The probe's last act is to leave for the listener's page: give it the time to try.
    await new Promise((ok) => setTimeout(ok, 1500));
    // Views that leave for a data: and a blob: document of their own making.
    // A plugin's page view shows one at a time: one after the other there.
    for (const [i, view] of plan.escapes.entries()) {
      let sent = false;
      await shown(plan, view, (m, reply) => {
        if (m.probe === "ready" && !sent) (sent = true), reply({ escape: { port: plan.port, to: ["data", "blob"][i] } });
      });
      if (plan.child) await new Promise((ok) => setTimeout(ok, 3000));
    }
    if (!plan.child) await new Promise((ok) => setTimeout(ok, 3000));
    if (plan.plugin_loop) report.plugin_loop = await pluginLoop(plan);
  } else report.probe = "not run: plugins get no sealed web view on macOS";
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
  for (const close of closing) await close().catch(() => {});
  if (plan.page) report.page = await pageScripts(plan);
  await invoke("sealed_check_done", { report });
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

/** A plugin's page that loops for ever (plugin_page.rs): the app's page keeps answering, and the
 *  watchdog ends the page. */
async function pluginLoop(plan) {
  const out = { started: false, answered: false, ended: false };
  try {
    let started, ended;
    const go = new Promise((ok) => (started = ok));
    const gone = new Promise((ok) => (ended = ok));
    await pluginPage(plan.plugin_loop, (m) => m?.loop === "started" && started(), ended);
    out.started = (await Promise.race([go.then(() => true), new Promise((ok) => setTimeout(() => ok(false), 30000))])) === true;
    if (out.started) {
      await new Promise((ok) => setTimeout(ok, 1500));
      // Timers and the app's calls still run here while it loops.
      out.answered = await Promise.race([
        new Promise((ok) => setTimeout(ok, 0)).then(() => invoke("sealed_check_plugin_pages")).then((n) => n === 1),
        new Promise((ok) => setTimeout(() => ok(false), 10000)),
      ]);
      out.ended = await Promise.race([gone.then(() => true), new Promise((ok) => setTimeout(() => ok(false), 60000))]);
    }
    out.left = await invoke("sealed_check_plugin_pages");
  } catch (err) {
    out.error = String(err?.message ?? err);
  }
  return out;
}
