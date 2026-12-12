// Run with: node --test crates/izumi-talk-bridge/ui/p2l_bridge.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { IzumiLiveStage } from "./p2l_bridge.js";

globalThis.requestAnimationFrame ??= () => 1;
globalThis.cancelAnimationFrame ??= () => {};

function fakeCanvas() {
  const handlers = {};
  return {
    addEventListener: (name, fn) => (handlers[name] = fn),
    fire: (name, ev = { preventDefault() {} }) => handlers[name](ev),
  };
}

const okPlayer = () => ({ unload() {}, update() {}, draw() {} });

test("restore failure is reported, stays paused, and can be retried", async () => {
  const errors = [];
  let fail = true;
  const canvas = fakeCanvas();
  const stage = new IzumiLiveStage(
    canvas,
    async () => {
      if (fail) throw new Error("model gone");
      return okPlayer();
    },
    { onError: (e, phase) => errors.push([e.message, phase]) },
  );
  fail = false;
  await stage.switchModel("a.p2lrt");
  fail = true;

  canvas.fire("webglcontextlost");
  assert.equal(stage.paused, true);
  await stage.restoreAfterContextLoss();
  assert.deepEqual(errors, [["model gone", "restore"]]);
  assert.equal(stage.paused, true);
  assert.equal(stage.failed, true);
  assert.equal(stage.player, null);

  fail = false;
  assert.equal(await stage.restoreAfterContextLoss(), true);
  assert.equal(stage.paused, false);
  assert.equal(stage.failed, false);
  assert.ok(stage.player);
});

test("context restored event path does not leak an unhandled rejection", async () => {
  const errors = [];
  const canvas = fakeCanvas();
  const stage = new IzumiLiveStage(
    canvas,
    async () => {
      throw new Error("boom");
    },
    { onError: (e) => errors.push(e.message) },
  );
  stage.activeModelUrl = "x.p2lrt";
  canvas.fire("webglcontextrestored");
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(errors, ["boom"]);
});

test("stale switchModel result is unloaded", async () => {
  let unloaded = 0;
  const canvas = fakeCanvas();
  const resolvers = [];
  const stage = new IzumiLiveStage(
    canvas,
    () => new Promise((res) => resolvers.push(res)),
  );
  const first = stage.switchModel("a");
  const second = stage.switchModel("b");
  resolvers[0]({ unload: () => unloaded++ });
  resolvers[1](okPlayer());
  await Promise.all([first, second]);
  assert.equal(unloaded, 1);
  assert.ok(stage.player);
});
