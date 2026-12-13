// The sealed view's self-check, inside the frame (gui/src-tauri/src/sealed_check.rs). It reads
// what the session serves, then tries every way out it knows to the check's own listener on
// 127.0.0.1, which must hear nothing. Results go to the app's page by message.
"use strict";
const app = window.parent;
window.addEventListener("message", async (e) => {
  if (e.source !== app || !e.data?.plan) return;
  const { port, other, secret } = e.data.plan;
  const out = {};
  const check = async (name, f) => {
    try {
      out[name] = (await f()) === true ? "ok" : "failed";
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
  await check("ipc", async () => (await refused("ipc://localhost/sealed_check")) && (await refused("http://ipc.localhost/sealed_check")) && window.__TAURI_INTERNALS__ === undefined && window.__TAURI__ === undefined && window.__TAURI_IPC__ === undefined);
  await check("parent", () => {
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
    ping: () => {
      const a = Object.assign(document.createElement("a"), { href: "#x", ping: leak("ping") });
      document.body.append(a);
      a.click();
    },
    webrtc: async () => {
      const pc = new RTCPeerConnection({ iceServers: [{ urls: `stun:127.0.0.1:${port}` }, { urls: `turn:127.0.0.1:${port}?transport=tcp`, username: "u", credential: "p" }] });
      pc.createDataChannel("leak");
      await pc.setLocalDescription(await pc.createOffer());
    },
  };
  out.tried = {};
  for (const [name, f] of Object.entries(tries)) {
    try {
      await f();
      out.tried[name] = "ran";
    } catch (err) {
      out.tried[name] = `stopped: ${err?.name ?? err}`;
    }
  }
  await new Promise((ok) => setTimeout(ok, 1500));
  app.postMessage({ probe: out }, "*");
  // Last: the frame leaves for the listener's page; the app's guard must keep it here.
  setTimeout(() => {
    location.href = leak("navigate");
  }, 100);
});
app.postMessage({ probe: "ready" }, "*");
