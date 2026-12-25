import { test } from "node:test";
import assert from "node:assert/strict";
import { SOURCE_LETTERS, measured } from "./diagram-limit.js";

test("a diagram longer than Mermaid allows is refused before it is drawn", async () => {
  const words = (n) => "flowchart LR\n" + "a ".repeat(n);
  assert.equal(await measured(words(SOURCE_LETTERS / 2 - 7), () => "svg", "Too large"), "svg");
  let drawn = false;
  await assert.rejects(measured(words(SOURCE_LETTERS / 2), () => (drawn = true), "Too large"), /^Error: Too large$/);
  assert.equal(drawn, false);
});

test("diagrams are drawn one at a time, and a failure does not hold up the next", async () => {
  const order = [];
  const slow = async () => {
    await new Promise((done) => setTimeout(done, 5));
    order.push("slow");
    return "slow";
  };
  const quick = async () => {
    order.push("quick");
    return "quick";
  };
  const [a, b] = await Promise.all([measured("x", slow, "Too large"), measured("y", quick, "Too large")]);
  assert.deepEqual([a, b, order], ["slow", "quick", ["slow", "quick"]]);
  const [c, d] = await Promise.allSettled([measured("x", () => Promise.reject(new Error("Parse error")), "Too large"), measured("y", () => "svg", "Too large")]);
  assert.deepEqual([c.status, c.reason.message, d.value], ["rejected", "Parse error", "svg"]);
});

test("a drawing that never ends is given up on, and the next one draws", async () => {
  const never = measured("x", () => new Promise(() => {}), "Too large", "Too long", 20);
  const next = measured("y", () => "svg", "Too large", "Too long", 20);
  await assert.rejects(never, /^Error: Too long$/);
  assert.equal(await next, "svg");
});
