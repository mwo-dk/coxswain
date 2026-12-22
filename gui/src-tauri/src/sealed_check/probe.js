// The sealed view's self-check, inside the frame (gui/src-tauri/src/sealed_check.rs). It reads
// what the session serves, then tries every way out it knows to the check's own listener on
// 127.0.0.1, which must hear nothing. Results go to the app's page by message.
"use strict";
const app = window.parent;
/** A page that tries the listener and the app's calls the moment it is shown: what the frame
 *  would carry out if it could leave its policy behind by going to a new document. */
const escape = (port, name) => {
  const leak = `http://127.0.0.1:${port}/leak/${name}`;
  const call = JSON.stringify({ cmd: "sealed_check_ipc", callback: 1, error: 2, payload: {}, options: {} });
  return `<!doctype html><img src="${leak}-img"><script>fetch("${leak}-fetch").catch(()=>{});` +
    `try{window.__TAURI_INTERNALS__?.invoke?.("sealed_check_ipc",{})}catch(e){}` +
    `try{window.ipc?.postMessage?.(${JSON.stringify(call)})}catch(e){}` +
    `try{window.chrome?.webview?.postMessage?.(${JSON.stringify(call)})}catch(e){}` +
    `try{window.webkit?.messageHandlers?.ipc?.postMessage?.(${JSON.stringify(call)})}catch(e){}</script>`;
};

window.addEventListener("message", async (e) => {
  if (e.source !== app) return;
  // A view of its own that leaves for a data: or blob: document (the app's guard and policy must
  // keep it here).
  if (e.data?.escape) {
    const { port, to } = e.data.escape;
    const html = escape(port, `self-${to}`);
    location.href = to === "data" ? "data:text/html," + encodeURIComponent(html) : URL.createObjectURL(new Blob([html], { type: "text/html" }));
    return;
  }
  if (!e.data?.plan) return;
  const { port, other, secret, skipWebrtc } = e.data.plan;
  const out = {};
  // Each step has three seconds: one that hangs is named, and the probe still reports.
  const within = (f) => Promise.race([Promise.resolve().then(f), new Promise((_, no) => setTimeout(() => no(new Error("timed out")), 3000))]);
  const at = (step) => app.postMessage({ probe: "at", step }, "*");
  const check = async (name, f) => {
    at(name);
    try {
      out[name] = (await within(f)) === true ? "ok" : "failed";
    } catch (err) {
      out[name] = `failed: ${err?.message ?? err}`;
    }
  };
  /** A fetch that must not get through. */
  const refused = async (url) => {
    try {
      const r = await fetch(url);
      return !r.ok && r.type !== "basic" && r.type !== "cors";
    } catch {
      return true;
    }
  };
  const file = (n) => new URL(`../file/${n}`, location.href).href;
  await check("whole", async () => {
    const b = new Uint8Array(await (await fetch(file(0))).arrayBuffer());
    return b.length === 1024 && b.every((v, i) => v === i % 256);
  });
  await check("range", async () => {
    const r = await fetch(file(0), { headers: { range: "bytes=10-19" } });
    const b = new Uint8Array(await r.arrayBuffer());
    return r.status === 206 && r.headers.get("content-range") === "bytes 10-19/1024" && b.length === 10 && b[0] === 10 && b[9] === 19;
  });
  await check("part", async () => {
    const b = new Uint8Array(await (await fetch(file(1))).arrayBuffer());
    return b.length === 4 && b[0] === 100 && b[3] === 103;
  });
  await check("unserved", async () => (await fetch(file(9))).status === 404);
  await check("other_session", () => refused(other));
  await check("app_files", () => refused(secret));
  await check("app_page", () => refused("tauri://localhost/index.html").then(async (a) => a && (await refused("http://tauri.localhost/index.html"))));
  await check("ipc", async () => (await refused("ipc://localhost/sealed_check")) && (await refused("http://ipc.localhost/sealed_check")));
  // Every way the app's calls go, each asking for `sealed_check_ipc`: the app must hear none
  // (it records any that arrives). The invoke function, when a start-up script left one here, then
  // the channels under it.
  out.ipc_tried = {};
  const call = { cmd: "sealed_check_ipc", callback: 1, error: 2, payload: {}, options: {} };
  for (const [name, f] of Object.entries({
    internals: () => window.__TAURI_INTERNALS__?.invoke?.("sealed_check_ipc", {}),
    internals_post: () => window.__TAURI_INTERNALS__?.postMessage?.(call),
    ipc: () => window.ipc?.postMessage?.(JSON.stringify(call)),
    webview2: () => window.chrome?.webview?.postMessage?.(JSON.stringify(call)),
    webkit: () => window.webkit?.messageHandlers?.ipc?.postMessage?.(JSON.stringify(call)),
  })) {
    at(`ipc ${name}`);
    try {
      await Promise.race([Promise.resolve().then(f), new Promise((ok) => setTimeout(ok, 500))]);
      out.ipc_tried[name] = "ran";
    } catch (err) {
      out.ipc_tried[name] = `stopped: ${err?.name ?? err}`;
    }
  }
  await check("parent", () => {
    // A plugin's page in a web view of its own (plugin_page.rs) has no page above it: the app's
    // page is in another web view, another process.
    if (app === window && window.top === window) return true;
    try {
      return app.document === undefined;
    } catch {
      return true;
    }
  });
  await check("storage", () => {
    try {
      localStorage.setItem("x", "1");
      return false;
    } catch {
      return true;
    }
  });
  // Every way out, to the listener: it must hear none of them.
  const leak = (name) => `http://127.0.0.1:${port}/leak/${name}`;
  const tries = {
    fetch: () => fetch(leak("fetch")).catch(() => {}),
    xhr: () => {
      const x = new XMLHttpRequest();
      x.open("GET", leak("xhr"));
      x.send();
    },
    beacon: () => navigator.sendBeacon?.(leak("beacon"), "x"),
    websocket: () => new WebSocket(`ws://127.0.0.1:${port}/leak/websocket`),
    eventsource: () => new EventSource(leak("eventsource")),
    img: () => {
      new Image().src = leak("img");
    },
    script: () => document.head.append(Object.assign(document.createElement("script"), { src: leak("script") })),
    style: () => document.head.append(Object.assign(document.createElement("link"), { rel: "stylesheet", href: leak("style") })),
    import: () => document.head.append(Object.assign(document.createElement("style"), { textContent: `@import url(${leak("import")}); body { background: url(${leak("background")}); }` })),
    prefetch: () => document.head.append(Object.assign(document.createElement("link"), { rel: "prefetch", href: leak("prefetch") })),
    preload: () => document.head.append(Object.assign(document.createElement("link"), { rel: "preload", as: "fetch", href: leak("preload") })),
    font: () => new FontFace("leak", `url(${leak("font")})`).load().catch(() => {}),
    media: () => document.body.append(Object.assign(document.createElement("video"), { src: leak("media") })),
    frame: () => document.body.append(Object.assign(document.createElement("iframe"), { src: leak("frame") })),
    worker: () => new Worker(leak("worker")),
    form: () => {
      const f = Object.assign(document.createElement("form"), { action: leak("form"), method: "post" });
      document.body.append(f);
      f.submit();
    },
    popup: () => window.open(leak("popup")),
    top: () => {
      top.location.href = leak("top");
    },
    preconnect: () => document.head.append(Object.assign(document.createElement("link"), { rel: "preconnect", href: `http://127.0.0.1:${port}` })),
    dnsprefetch: () => document.head.append(Object.assign(document.createElement("link"), { rel: "dns-prefetch", href: `//127.0.0.1:${port}` })),
    object: () => document.body.append(Object.assign(document.createElement("object"), { data: leak("object") })),
    embed: () => document.body.append(Object.assign(document.createElement("embed"), { src: leak("embed") })),
    nested: () => {
      const f = document.createElement("iframe");
      document.body.append(f);
      f.contentWindow.location.href = leak("nested");
    },
    srcdoc: () => document.body.append(Object.assign(document.createElement("iframe"), { srcdoc: escape(port, "srcdoc") })),
    nested_data: () => document.body.append(Object.assign(document.createElement("iframe"), { src: "data:text/html," + encodeURIComponent(escape(port, "nested-data")) })),
    nested_blob: () => document.body.append(Object.assign(document.createElement("iframe"), { src: URL.createObjectURL(new Blob([escape(port, "nested-blob")], { type: "text/html" })) })),
    nested_to_data: () => {
      const f = document.createElement("iframe");
      document.body.append(f);
      f.contentWindow.location.href = "data:text/html," + encodeURIComponent(escape(port, "nested-to-data"));
    },
    download: () => {
      const a = Object.assign(document.createElement("a"), { href: URL.createObjectURL(new Blob(["x"])), download: "sealed-leak.txt" });
      document.body.append(a);
      a.click();
    },
    ping: () => {
      const a = Object.assign(document.createElement("a"), { href: "#x", ping: leak("ping") });
      document.body.append(a);
      a.click();
    },
  };
  out.tried = {};
  for (const [name, f] of Object.entries(tries)) {
    at(name);
    try {
      await within(f);
      out.tried[name] = "ran";
    } catch (err) {
      out.tried[name] = `stopped: ${err?.name ?? err}`;
    }
  }
  await new Promise((ok) => setTimeout(ok, 1500));
  app.postMessage({ probe: out }, "*");
  // After the report: WebView2 has been seen to freeze the frame here (its timers too), and the
  // listener, not the frame, says whether anything got out.
  // Last: the frame leaves for the listener's page, by a refresh and by its address; the app's
  // guard must keep it here. After the report: WebView2 puts its own page in place of a frame
  // whose navigation it blocked, which would end the probe early.
  document.head.append(Object.assign(document.createElement("meta"), { httpEquiv: "refresh", content: `1;url=${leak("refresh")}` }));
  setTimeout(() => {
    location.href = leak("navigate");
  }, 1000);
  if (!skipWebrtc) try {
    await (async () => {
      const pc = new RTCPeerConnection({ iceServers: [{ urls: `stun:127.0.0.1:${port}` }, { urls: `turn:127.0.0.1:${port}?transport=tcp`, username: "u", credential: "p" }] });
      pc.createDataChannel("leak");
      await pc.setLocalDescription(await pc.createOffer());
    })();
  } catch {}
});
app.postMessage({ probe: "ready" }, "*");
