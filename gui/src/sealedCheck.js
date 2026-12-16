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

export async function run(plan) {
  /** What to close once every viewer has reported. */
  const closing = [];
  const report = { engine: navigator.userAgent };
  // macOS: plugins get no sealed web view there (WKWebView lets a page's preconnect and WebRTC
  // out), so the probe, which stands for a plugin's page, does not run; the built-ins do.
  if (plan.probe) {
    let step = "loading";
    report.probe = await within(180000, (ok) => {
      frame(plan.probe, (m, reply) => {
        if (m.probe === "ready") reply({ plan: { port: plan.port, other: plan.other, secret: plan.secret, skipWebrtc: plan.skip_webrtc } });
        else if (m.probe === "at") step = m.step;
        else if (m.probe && typeof m.probe === "object") ok(m.probe);
      });
    });
    if (report.probe === "timed out") report.probe = `timed out at ${step}`;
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
  await invoke("sealed_check_done", { report });
}
