"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const vm = require("node:vm");
const { createTranslationController } = require("../ui/translation-controller.js");

function fake() {
  const calls = [];
  const translate = (args) => new Promise((resolve, reject) => calls.push({ args, resolve, reject }));
  return { calls, c: createTranslationController({ translate }) };
}

test("idle, draft, pending, success and original submitted text are explicit", async () => {
  const { c, calls } = fake();
  const phases = [];
  const unsubscribe = c.subscribe(({ phase }) => phases.push(phase));
  assert.equal(c.getState().phase, "idle");
  c.setDraft("  xin chào  ");
  const task = c.submit("en ");
  assert.equal(c.getState().phase, "pending");
  await Promise.resolve();
  assert.deepEqual(calls[0].args, { text: "xin chào", targetLang: "en" });
  c.setDraft("bản nháp mới");
  calls[0].resolve("hello");
  assert.equal(await task, "success");
  assert.deepEqual(c.getState(), {
    phase: "success", draft: "bản nháp mới", sourceText: "xin chào", targetLang: "en",
    result: "hello", error: null, requestId: 1,
  });
  assert.deepEqual(phases, ["draft", "pending", "pending", "success"]);
  assert.equal(Object.isFrozen(c.getState()), true);
  unsubscribe();
  c.setDraft("");
  assert.equal(c.getState().phase, "idle");
  assert.equal(phases.length, 4);
});

test("whitespace and repeated submissions do not call the adapter twice", async () => {
  const { c, calls } = fake();
  c.setDraft("\n ");
  assert.equal(await c.submit("en"), "empty");
  assert.equal(calls.length, 0);
  c.setDraft("xin chào");
  const first = c.submit("en");
  c.setDraft(" xin chào ");
  const second = c.submit(" en ");
  assert.equal(first, second);
  await Promise.resolve();
  assert.equal(calls.length, 1);
  calls[0].resolve("hello");
  assert.equal(await second, "success");
});

test("newer target wins; ignore an older error after success", async () => {
  const { c, calls } = fake();
  c.setDraft("xin chào");
  const old = c.submit("en");
  await Promise.resolve();
  const newest = c.submit("fr");
  await Promise.resolve();
  calls[1].resolve("bonjour");
  assert.equal(await newest, "success");
  calls[0].reject(new Error("Authorization: Bearer example-secret"));
  assert.equal(await old, "stale");
  assert.equal(c.getState().result, "bonjour");
  assert.equal(c.getState().targetLang, "fr");
  assert.equal(c.getState().error, null);
});

test("ignore late success after newer failure; preserve draft and allow retry", async () => {
  const { c, calls } = fake();
  c.setDraft("old");
  const old = c.submit("vi");
  await Promise.resolve();
  c.setDraft("new");
  const newest = c.submit("vi");
  await Promise.resolve();
  calls[1].reject("Authorization: Bearer do-not-display");
  assert.equal(await newest, "error");
  calls[0].resolve("obsolete");
  assert.equal(await old, "stale");
  assert.equal(c.getState().phase, "error");
  assert.equal(c.getState().draft, "new");
  assert.equal(c.getState().result, null);
  assert.equal(c.getState().error, "Không dịch được. Hãy thử lại.");
  assert.doesNotMatch(JSON.stringify(c.getState()), /Authorization|Bearer|do-not-display/);
  const retry = c.submit("vi");
  await Promise.resolve();
  assert.equal(c.getState().requestId, 3);
  calls[2].resolve("mới");
  assert.equal(await retry, "success");
  assert.equal(c.getState().result, "mới");
});

test("superseded before dispatch never calls provider", async () => {
  const { c, calls } = fake();
  c.setDraft("text");
  const old = c.submit("en");
  const newest = c.submit("vi");
  assert.equal(await old, "stale");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].args.targetLang, "vi");
  calls[0].resolve("mới");
  assert.equal(await newest, "success");
});

test("invalid adapter replies and synchronous exceptions become safe retryable errors", async () => {
  for (const translate of [() => "", () => null, () => { throw new Error("private"); }]) {
    const c = createTranslationController({ translate });
    c.setDraft("sample");
    assert.equal(await c.submit("en"), "error");
    assert.equal(c.getState().error, "Không dịch được. Hãy thử lại.");
    assert.equal(c.getState().draft, "sample");
  }
});

test("observer failures never replace a successful translation", async () => {
  const c = createTranslationController({ translate: () => "result" });
  const residues = [];
  c.subscribe(() => { throw new Error("observer error"); });
  c.subscribe(({ phase }) => residues.push(phase));
  c.setDraft("sample");
  assert.equal(await c.submit("en"), "success");
  assert.deepEqual(residues, ["draft", "pending", "success"]);
});

test("classic browser script exposes controller with no DOM or native dependencies", () => {
  const context = { window: {} };
  vm.runInNewContext(readFileSync(require.resolve("../ui/translation-controller.js"), "utf-8"), context);
  assert.equal(typeof context.window.NioTranslation.createTranslationController, "function");
});
