import { test } from "node:test";
import assert from "node:assert/strict";
import { Thumbs, thumbJob, SUPERSEDED } from "./thumbs.js";

/** A clock moved by hand, and a backend that answers when told. */
function rig() {
  let timer = null;
  const asked = [];
  const known = new Map();
  const ask = (cmd, args) => new Promise((resolve, reject) => asked.push({ cmd, args, resolve, reject }));
  const q = new Thumbs(ask, known, { setTimer: (f) => (timer = f), clearTimer: () => (timer = null) });
  const settle = async () => {
    const f = timer;
    timer = null;
    f?.();
    await new Promise((r) => setImmediate(r));
  };
  return { q, asked, known, settle };
}

const video = (i) => ({ path: `/v/${i}.mp4`, name: `${i}.mp4`, modified: 1, size: 2 });
const jobs = (from, n) => Array.from({ length: n }, (_, i) => thumbJob(video(from + i), "video", "ffmpeg", false));

test("scrolling through 3,000 videos asks only for the tiles in view once it settles", async () => {
  const { q, asked, settle } = rig();
  // Holding PageDown: a new screenful of 30 tiles each step, none settled.
  for (let at = 0; at < 3000; at += 30) q.want(jobs(at, 30));
  await settle();
  assert.equal(asked.length, 30, "jobs started stay at the count in view");
  assert.deepEqual(asked.map((a) => a.args.path), jobs(2970, 30).map((j) => j.args.path));
  assert.ok(asked.every((a) => a.args.round === 1 && a.args.lane === q.lane));
});

test("a newer batch supersedes the older one; its tiles still in view are asked again", async () => {
  const { q, asked, known, settle } = rig();
  q.want(jobs(0, 4));
  await settle();
  q.want(jobs(2, 4));
  await settle();
  assert.equal(asked.length, 8);
  assert.ok(asked.slice(4).every((a) => a.args.round === 2));
  // The first batch's jobs come back superseded: nothing known, the newer ones stand.
  asked.slice(0, 4).forEach((a) => a.reject(SUPERSEDED));
  asked[4].resolve("/cache/2.png");
  asked[5].resolve(null);
  await new Promise((r) => setImmediate(r));
  assert.equal(known.get(jobs(2, 1)[0].key), "/cache/2.png");
  assert.equal(known.get(jobs(3, 1)[0].key), null, "none can be made: its icon");
  assert.ok(!known.has(jobs(0, 1)[0].key), "superseded: asked again when in view");
  assert.equal(q.pending.size, 2, "the second batch's last two still wait");
  // What is known is not asked for again.
  q.want(jobs(2, 2));
  await settle();
  assert.equal(asked.length, 8);
});

test("only tiles whose picture the backend makes get a job; an old picture keeps its PNG", async () => {
  const e = { path: "/p/a.pcx", name: "a.pcx" };
  assert.equal(thumbJob({ ...e, online: true }, "picture", undefined, false), null);
  assert.equal(thumbJob(e, "image", undefined, false), null);
  assert.equal(thumbJob(e, "audio", "waveform", false), null);
  assert.equal(thumbJob({ ...e, name: "x.drawio" }, "drawio", undefined, false), null, "draw.io's exports off");
  assert.equal(thumbJob({ ...e, name: "x.drawio.svg" }, "drawio", undefined, true), null, "shows itself");
  assert.equal(thumbJob({ ...e, name: "x.drawio" }, "drawio", undefined, true).cmd, "drawio_thumbnail");
  const { q, asked, known, settle } = rig();
  const job = thumbJob(e, "picture", undefined, false);
  q.want([job]);
  await settle();
  assert.deepEqual(asked[0].args, { path: "/p/a.pcx", page: 0, side: 256 }, "no batch number: not media_thumbnail");
  // Still being made at the next settle: not asked again, as no batch supersedes it.
  q.want([job]);
  await settle();
  assert.equal(asked.length, 1);
  asked[0].resolve({ file: "/cache/a.png", pages: 1 });
  await new Promise((r) => setImmediate(r));
  assert.equal(known.get(job.key), "/cache/a.png");
});

test("the window's own timers are never called as methods of another object", () => {
  const { setTimeout: set, clearTimeout: clear } = globalThis;
  // As a browser's: they throw on any `this` but the window (node's do not).
  const own = (f) =>
    function (...a) {
      if (this !== undefined && this !== globalThis) throw new TypeError("Can only call Window's timers on instances of Window");
      return f(...a);
    };
  Object.assign(globalThis, { setTimeout: own(set), clearTimeout: own(clear) });
  try {
    const q = new Thumbs(() => null, new Map());
    q.want([]);
    q.stop();
  } finally {
    Object.assign(globalThis, { setTimeout: set, clearTimeout: clear });
  }
});
