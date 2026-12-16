import { defineConfig } from "vite";
import { define } from "./vite.config.js";

// The documents' viewer (gui/sealed/docs), built after the page into dist/vendor/docs: a page
// of its own that the sealed web view serves (gui/src-tauri/src/sealed.rs, `viewer`), with
// relative addresses, as it is served under a session's own path.
export default defineConfig({
  root: new URL("./sealed/docs", import.meta.url).pathname,
  base: "./",
  define,
  build: { outDir: new URL("./dist/vendor/docs", import.meta.url).pathname, emptyOutDir: true, target: "es2022", chunkSizeWarningLimit: 4000 },
  logLevel: "warn",
});
