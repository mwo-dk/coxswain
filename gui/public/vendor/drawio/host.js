// Coxswain's host for draw.io's viewer (docs/previews/diagrams.md). It runs in a sealed web view
// (gui/src-tauri/src/sealed.rs): a frame sandboxed to scripts only, with no origin, whose policy
// lets it load from its own session alone. The app sends the diagram's XML by message, then the
// page to show; the frame answers "ready", "shown" or an error. It works offline: shapes from
// draw.io's extra libraries (AWS, Azure, …) that the viewer would fetch from diagrams.net show
// as plain boxes.
"use strict";
(() => {
  // Every path the viewer would otherwise take from diagrams.net: inside the session, where
  // nothing answers.
  const none = "none";
  Object.assign(window, { STENCIL_PATH: none, SHAPES_PATH: none, STYLE_PATH: none, GRAPH_IMAGE_PATH: none, PROXY_URL: none, DRAW_MATH_URL: none, DRAWIO_LIGHTBOX_URL: none, mxImageBasePath: none, mxBasePath: none, mxLoadResources: false, mxLoadStylesheets: false });
  const app = window.parent;
  const tell = (m) => app.postMessage({ drawio: true, ...m }, "*");
  const ready = new Promise((ok, fail) => {
    const s = document.createElement("script");
    s.src = "viewer-static.min.js";
    s.onload = () => {
      // No MathJax: the viewer would load DRAW_MATH_URL's script, find nothing and keep a
      // diagram with maths hidden for good. This is its own "maths did not load" path: the
      // labels show their TeX as text.
      window.Editor.MathJaxRender = () => window.Editor.onMathJaxDone();
      ok();
    };
    s.onerror = () => fail(new Error("draw.io viewer"));
    document.head.append(s);
  });
  let viewer = null;
  window.addEventListener("message", async (e) => {
    if (e.source !== app || !e.data || typeof e.data !== "object") return;
    const m = e.data;
    try {
      if (typeof m.xml === "string") {
        await ready;
        const el = document.getElementById("diagram");
        el.replaceChildren();
        viewer = new window.GraphViewer(el, window.mxUtils.parseXml(m.xml).documentElement, { nav: true, lightbox: false, toolbar: "zoom layers", "toolbar-nohide": true, "toolbar-position": "top", resize: true, center: true });
        tell({ shown: true });
      } else if (Number.isInteger(m.page)) viewer?.selectPage?.(m.page);
    } catch (err) {
      tell({ error: String(err?.message ?? err) });
    }
  });
  ready.then(() => tell({ ready: true }), (err) => tell({ error: String(err.message) }));
})();
