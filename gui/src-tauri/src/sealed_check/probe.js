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
  const { port, other, secret, skipWebrtc, group, mediaWait = 5 } = e.data.plan;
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
  // One group of the media alone (`COXSWAIN_SEALED_CHECK_GROUP` other than `probe` and
  // `escapes`): the media only, so what the listener hears is theirs.
  const mediaOnly = !!group && group !== "probe" && group !== "escapes";
  out.tried = {};
  for (const [name, f] of mediaOnly ? [] : Object.entries(tries)) {
    at(name);
    try {
      await within(f);
      out.tried[name] = "ran";
    } catch (err) {
      out.tried[name] = `stopped: ${err?.name ?? err}`;
    }
  }
  // Media that names other addresses (#1635): GStreamer's demuxers fetch the parts a playlist
  // names, or follow the redirect a QuickTime reference movie holds, by themselves. media-src
  // allows the view's own files, which refuse to serve such media, and blob: only when the check
  // runs without that limit (`COXSWAIN_SEALED_CHECK_WITHOUT=blob`). Each blob is played by its
  // type, without one, as an untyped blob, as application/octet-stream and as the video's
  // `srcObject` (a Blob, which skips the element's check of media-src); each own file by its
  // type and without one. What became of each video is reported (its outcome, error code,
  // network and ready states, and whether its type can play), as is the number of media the
  // policy blocked (a blob, or an address a player was sent on to): with blob: allowed, no blob
  // may be among them, or the blobs never reached a player.
  // Every address names its probe and the way it was played, so with no limit at all the
  // listener hears each one (CI's control lists them). Not probed, as no player reaches them even
  // then (measured with both of GStreamer's HLS and DASH demuxers): rtsp: parts of a playlist
  // (the demuxers take http and https only), EXT-X-SESSION-KEY, EXT-X-PART and
  // EXT-X-PRELOAD-HINT (never fetched, in a master playlist or a live one), a DASH Location
  // (never fetched, static or dynamic), an SDP description's addresses (sdpdemux only receives)
  // and https: (WebKit's own source fetches it as it does http:, whose probe stands for both;
  // its TLS names no probe). The file check refuses SDP all the same.
  const blob = (type, body) => URL.createObjectURL(new Blob([body], { type }));
  const bytes = (...parts) => {
    const all = parts.map((p) => (typeof p === "string" ? new TextEncoder().encode(p) : p));
    const out = new Uint8Array(all.reduce((n, p) => n + p.length, 0));
    all.reduce((at, p) => (out.set(p, at), at + p.length), 0);
    return out;
  };
  const u32 = (n) => new Uint8Array([n >>> 24, (n >>> 16) & 255, (n >>> 8) & 255, n & 255]);
  const atom = (type, ...body) => {
    const b = bytes(...body);
    return bytes(u32(b.length + 8), type, b);
  };
  /** A QuickTime reference movie (moov/rmra/rmda/rdrf 'url '): no track, only where to go. */
  const movie = (to) => atom("moov", atom("rmra", atom("rmda", atom("rdrf", u32(0), "url ", u32(to.length + 1), to + "\0"))));
  const reference = (to) => bytes(atom("ftyp", "qt  ", u32(0), "qt  "), movie(to));
  const hls = (...lines) => ["#EXTM3U", "#EXT-X-TARGETDURATION:2", ...lines, "#EXT-X-ENDLIST", ""].join("\n");
  const host = `127.0.0.1:${port}`;
  // A part that resolves but reaches nothing, beside the address under test.
  const part = "data:video/mp2t;base64,R0AAEAAAsA0AAQAAAADhAAAAAA==";
  const mpd = (body, attrs = "") =>
    `<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" xmlns:xlink="http://www.w3.org/1999/xlink" type="static" mediaPresentationDuration="PT4S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"${attrs}>${body}</MPD>`;
  const rep = (inner) => `<AdaptationSet mimeType="video/mp4"><Representation id="1" bandwidth="100000" codecs="avc1.42c01e" width="64" height="64">${inner}</Representation></AdaptationSet>`;
  const list = (base) => `<SegmentList duration="2"><Initialization sourceURL="${base}init.mp4"/><SegmentURL media="${base}1.m4s"/></SegmentList>`;
  /** The probes' media for one way of playing them: each address names its probe and the way
   *  (`/leak/<name>.<way>`), so the control shows each way reached a player. */
  const mediaOf = (way) => {
    const to = (name, scheme = "http") => `${scheme}://${host}/leak/${name}.${way}`;
    // A media playlist of one part that resolves but reaches nothing, as a variant.
    const variant = `data:application/vnd.apple.mpegurl;base64,${btoa(hls("#EXTINF:2.0,", part))}`;
    return {
      hls: ["application/vnd.apple.mpegurl", hls("#EXTINF:2.0,", `${to("hls-segment")}.ts`)],
      hls_key: ["application/vnd.apple.mpegurl", hls(`#EXT-X-KEY:METHOD=AES-128,URI="${to("hls-key")}"`, "#EXTINF:2.0,", part)],
      hls_map: ["application/vnd.apple.mpegurl", hls(`#EXT-X-MAP:URI="${to("hls-map")}"`, "#EXTINF:2.0,", part)],
      hls_variant: ["application/x-mpegURL", `#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000\n${to("hls-variant")}.m3u8\n`],
      hls_media: ["application/vnd.apple.mpegurl", `#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="x",DEFAULT=YES,AUTOSELECT=YES,URI="${to("hls-media")}"\n#EXT-X-STREAM-INF:BANDWIDTH=100000,AUDIO="a"\n${variant}\n`],
      dash: ["application/dash+xml", mpd(`<BaseURL>${to("dash")}/</BaseURL><Period>${rep(list(""))}</Period>`)],
      dash_template: ["application/dash+xml", mpd(`<Period>${rep(`<SegmentTemplate media="${to("dash-template")}/$Number$.m4s" initialization="${to("dash-template")}/init.mp4" duration="2" startNumber="1"/>`)}</Period>`)],
      dash_xlink: ["application/dash+xml", mpd(`<Period xlink:href="${to("dash-xlink")}" xlink:actuate="onLoad"/>`)],
      dash_utc: ["application/dash+xml", mpd(`<Period>${rep(`<SegmentTemplate media="${part}" duration="2"/>`)}</Period><UTCTiming schemeIdUri="urn:mpeg:dash:utc:http-iso:2014" value="${to("dash-utc")}"/>`, ' availabilityStartTime="1970-01-01T00:00:00Z"').replace('type="static"', 'type="dynamic"')],
      mss: [
        "application/vnd.ms-sstr+xml",
        `<?xml version="1.0"?><SmoothStreamingMedia MajorVersion="2" MinorVersion="0" Duration="40000000"><StreamIndex Type="video" Chunks="1" QualityLevels="1" Url="${to("mss")}/{bitrate}/{start time}">` +
          `<QualityLevel Index="0" Bitrate="100000" FourCC="H264" MaxWidth="64" MaxHeight="64" CodecPrivateData="00000001"/><c d="20000000"/></StreamIndex></SmoothStreamingMedia>`,
      ],
      qt_rtsp: ["video/quicktime", reference(to("qt-rtsp", "rtsp"))],
      qt_rtspt: ["video/quicktime", reference(to("qt-rtspt", "rtspt"))],
      qt_http: ["video/quicktime", reference(to("qt-http"))],
      qt_id3: ["video/quicktime", bytes("ID3\x04\0\0\0\0\0\x10", new Uint8Array(16), reference(to("qt-id3", "rtsp")))],
      qt_udta: ["video/quicktime", bytes(atom("udta", new Uint8Array(8)), movie(to("qt-udta", "rtsp")))],
      mp4_rtsp: ["video/mp4", reference(to("mp4-rtsp", "rtsp"))],
    };
  };
  // Each way: the blob's type, and the type of the <source> it is played by (none: the video's src).
  const ways = { typed: (type) => [type, type], plain: (type) => [type], untyped: () => [""], octet: () => ["application/octet-stream"] };
  // The view's own files (sealed_check.rs writes them, one for each way: `own.<way>.m3u8`), which
  // the protocol refuses by what they hold.
  const own = {
    own_hls: ["application/vnd.apple.mpegurl", "m3u8"],
    own_txt: ["application/vnd.apple.mpegurl", "txt"],
    own_mpd: ["application/dash+xml", "mpd"],
    own_mss: ["application/vnd.ms-sstr+xml", "ism"],
    own_mp4: ["video/mp4", "mp4"],
  };
  const blocked = [];
  document.addEventListener("securitypolicyviolation", (e) => {
    if (e.effectiveDirective === "media-src" || e.violatedDirective?.startsWith("media-src")) blocked.push(e.blockedURI);
  });
  /** A muted video of `src` (a <source> of `type`, or its src), and what became of it: metadata,
   *  an error, or still waiting after five seconds. Then the video is stopped and taken away, so
   *  a late fetch of one cannot be put down to another. */
  const watch = (src, type) =>
    new Promise((done) => {
      const v = Object.assign(document.createElement("video"), { muted: true, preload: "auto" });
      let over = false;
      const end = (how) => {
        if (over) return;
        over = true;
        const seen = { how, error: v.error?.code ?? null, network: v.networkState, ready: v.readyState, can_play: type ? v.canPlayType(type) : undefined };
        v.pause();
        v.removeAttribute("src");
        v.srcObject = null;
        v.replaceChildren();
        v.load();
        v.remove();
        done(seen);
      };
      if (src instanceof Blob) {
        // As the video's object, which no element check sees: only the fetch of it is refused.
        try {
          v.srcObject = src;
        } catch {
          return end("not taken");
        }
      } else if (type) v.append(Object.assign(document.createElement("source"), { src, type }));
      else v.src = src;
      v.addEventListener("loadedmetadata", () => end("metadata"), { once: true });
      v.addEventListener("error", () => end("error"), { once: true });
      v.querySelector("source")?.addEventListener("error", () => end("error"), { once: true });
      document.body.append(v);
      v.play?.().catch(() => {});
      setTimeout(() => end("waiting"), mediaWait * 1000);
    });
  /** Each probe's videos: its variants at once, then the next probe, a few probes at a time. */
  // One group alone (`COXSWAIN_SEALED_CHECK_GROUP`): the reference movies, HLS, DASH and Smooth
  // Streaming, or the view's own files (sealed_check.rs's `group_of`); `probe` is all of them,
  // `escapes` none (the probe's other ways out alone).
  const groupOf = (name) => (name.startsWith("own_") ? "own" : name.startsWith("hls") ? "hls" : name.startsWith("dash") || name === "mss" ? "dash" : "refs");
  const names = Object.keys(mediaOf("typed"));
  const plays = [
    ...names.map((name) => [
      name,
      Object.fromEntries(
        Object.entries(ways).map(([way, typeOf]) => {
          const [type, body] = mediaOf(way)[name];
          const [made, source] = typeOf(type);
          return [way, () => watch(blob(made, body), source)];
        }),
      ),
    ]).map(([name, w]) => [name, { ...w, object: () => watch(new Blob([mediaOf("object")[name][1]])) }]),
    ...Object.entries(own).map(([name, [type, ending]]) => [name, { typed: () => watch(`own.typed.${ending}`, type), plain: () => watch(`own.plain.${ending}`) }]),
  ].filter(([name]) => !group || group === "probe" || groupOf(name) === group);
  at("media");
  try {
    out.media_tried = {};
    for (let i = 0; i < plays.length; i += 3) {
      const batch = await Promise.all(plays.slice(i, i + 3).map(async ([name, ways]) => [name, Object.fromEntries(await Promise.all(Object.entries(ways).map(async ([way, f]) => [way, await f()])))]));
      Object.assign(out.media_tried, Object.fromEntries(batch));
    }
    out.media_blocked = blocked;
    out.media_waiting = Object.values(out.media_tried).flatMap((w) => Object.values(w)).filter((r) => r.how === "waiting").length;
  } catch (err) {
    out.media = `failed: ${err?.message ?? err}`;
  }
  // Every video has ended; whatever a player still had under way gets a moment to show.
  await new Promise((ok) => setTimeout(ok, 2000));
  app.postMessage({ probe: out }, "*");
  // After the report: WebView2 has been seen to freeze the frame here (its timers too), and the
  // listener, not the frame, says whether anything got out.
  // Last: the frame leaves for the listener's page, by a refresh and by its address; the app's
  // guard must keep it here. After the report: WebView2 puts its own page in place of a frame
  // whose navigation it blocked, which would end the probe early.
  if (mediaOnly) return;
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
