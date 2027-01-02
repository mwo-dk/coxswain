// The preview follows a transcript asked for while it is open (#2112): the module runs as the
// app runs it, compiled by Svelte for the browser, with a stand-in helper.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { compileModule } from "svelte/compiler";

const src = readFileSync(new URL("./transcript.svelte.js", import.meta.url), "utf8");
const js = compileModule(src, { generate: "client", filename: "transcript.svelte.js" }).js.code.replace(/(from |import )['"](svelte\/[^'"]+)['"]/g, (_, a, m) => `${a}"${import.meta.resolve(m)}"`);
const { follow, handOver } = await import(`data:text/javascript,${encodeURIComponent(js)}`);
const { effect_root, flush } = await import("svelte/internal/client");

/** Turns of the event loop until `is()`; the limit only ends a hang. */
async function until(is) {
  for (let i = 0; i < 2000 && !is(); i++) {
    flush();
    await new Promise((r) => setTimeout(r, 1));
  }
  assert.ok(is());
}

test("a recording transcribed while its preview is open is followed to its transcript", async () => {
  let answers = [null];
  let asked = 0;
  const invoke = async (what) => {
    if (what === "transcribe") {
      answers = [{ finished: false, place: 1, text: "" }, { finished: false, place: 0, done: 5, text: "[0:00] The" }, { finished: true, text: "[0:00] The harbour" }];
      return 1;
    }
    asked++;
    return answers.length > 1 ? answers.shift() : answers[0];
  };
  let tr;
  const stop = effect_root(() => {
    tr = follow(() => "/talk.mp3", invoke, 0, 0);
  });
  await until(() => asked === 1);
  assert.equal(tr.now, null);

  assert.equal(await handOver(["/talk.mp3"], invoke), 1);
  await until(() => tr.now?.finished);
  assert.equal(tr.now.text, "[0:00] The harbour");
  assert.equal(asked, 4, "asked no more once it is finished");
  stop();
});

test("the app hands files over only so", () => {
  const app = readFileSync(new URL("./app.svelte.js", import.meta.url), "utf8");
  assert.ok(app.includes("await handOver(plan.files, invoke)") && !app.includes('invoke("transcribe"'));
});
