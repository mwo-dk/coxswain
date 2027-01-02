// The preview follows a transcript asked for while it is open (#2112): the module runs as the
// app runs it, compiled by Svelte for the browser, with a stand-in helper.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { compileModule } from "svelte/compiler";

const src = readFileSync(new URL("./transcript.svelte.js", import.meta.url), "utf8");
const js = compileModule(src, { generate: "client", filename: "transcript.svelte.js" }).js.code.replace(/(from |import )['"](svelte\/[^'"]+)['"]/g, (_, a, m) => `${a}"${import.meta.resolve(m)}"`);
const { follow, handOver, LOST } = await import(`data:text/javascript,${encodeURIComponent(js)}`);
const { effect_root, flush, get, set, state: signal } = await import("svelte/internal/client");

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

const waiting = { finished: false, place: 1, text: "" };
const done = { finished: true, text: "[0:00] The harbour" };

/** Follow /talk.mp3 with these answers in turn, the last one for good; an Error is a failed call. */
function following(...answers) {
  const f = { asked: 0, tr: null, stop: null };
  const invoke = async (what) => {
    if (what === "transcribe") return 1;
    f.asked++;
    const a = answers.length > 1 ? answers.shift() : answers[0];
    if (a instanceof Error) throw a;
    return a;
  };
  f.invoke = invoke;
  f.stop = effect_root(() => {
    f.tr = follow(() => "/talk.mp3", invoke, 0, 0);
  });
  return f;
}
/** Some turns of the event loop, in which a loop still asking would ask. */
async function turns() {
  for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 1));
}

test("answers lost in the middle neither end it nor take the waiting line away", async () => {
  const f = following(waiting, null, new Error("busy"), null, waiting, null, done);
  await until(() => f.tr.now);
  await until(() => {
    assert.ok(f.tr.now, "never back to the button");
    return f.tr.now.finished;
  });
  assert.equal(f.asked, 7);
  f.stop();
});

test("an answer lost right after the files were handed over does not end it", async () => {
  const f = following(null, null, waiting, done);
  await until(() => f.asked === 1);
  await handOver(["/talk.mp3"], f.invoke);
  await until(() => f.tr.now?.finished);
  f.stop();
});

test("a queued recording shown again survives a lost first answer, one never queued is asked for once", async () => {
  const path = signal("/queued.mp3");
  const answers = { "/queued.mp3": [waiting, null, null, done], "/other.mp3": [null] };
  const asked = [];
  const invoke = async (_, { path: p }) => {
    asked.push(p);
    return answers[p].length > 1 ? answers[p].shift() : answers[p][0];
  };
  let tr;
  const stop = effect_root(() => {
    tr = follow(() => get(path), invoke, 0, 60_000);
  });
  await until(() => tr.now);
  stop();
  const again = effect_root(() => {
    tr = follow(() => get(path), invoke, 0, 0);
  });
  set(path, "/other.mp3");
  flush();
  await until(() => asked.includes("/other.mp3"));
  await turns();
  assert.equal(asked.filter((p) => p === "/other.mp3").length, 1);
  set(path, "/queued.mp3");
  flush();
  await until(() => tr.now?.finished);
  again();
});

test("no answer for good, as after Let the rest go, ends it", async () => {
  const f = following(waiting, null);
  await until(() => f.tr.now);
  await until(() => !f.tr.now);
  await turns();
  assert.equal(f.asked, 1 + LOST + 1);
  f.stop();
});

test("a recording nobody handed over is asked for once", async () => {
  const f = following(null);
  await until(() => f.asked === 1);
  await turns();
  assert.equal(f.asked, 1);
  f.stop();
});

test("a transcript that failed is shown as failed and asked for no more", async () => {
  const f = following(waiting, { failed: true, finished: false, text: "no sound" });
  await until(() => f.tr.now?.failed);
  await turns();
  assert.equal(f.asked, 2);
  f.stop();
});

test("an answer on its way for the file before is not shown for the next", async () => {
  const path = signal("/a.mp3");
  const late = {};
  const asked = [];
  const invoke = (_, { path: p }) => {
    asked.push(p);
    return new Promise((r) => (late[p] = r));
  };
  let tr;
  const stop = effect_root(() => {
    tr = follow(() => get(path), invoke, 0, 0);
  });
  await until(() => late["/a.mp3"]);
  set(path, "/b.mp3");
  flush();
  late["/a.mp3"](waiting);
  await until(() => late["/b.mp3"]);
  await turns();
  assert.equal(tr.now, null);
  late["/b.mp3"](done);
  await until(() => tr.now?.finished);
  await turns();
  assert.deepEqual(asked, ["/a.mp3", "/b.mp3"]);
  stop();
});

test("the app hands files over only so", () => {
  const app = readFileSync(new URL("./app.svelte.js", import.meta.url), "utf8");
  assert.ok(app.includes("await handOver(plan.files, invoke)") && !app.includes('invoke("transcribe"'));
});
