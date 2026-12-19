"use strict";

const { test } = require("node:test");
const assert = require("node:assert/strict");
const { mountResultControls } = require("../ui/result-controls.js");

class NodeStub {
  constructor(id = "") {
    this.id = id;
    this.hidden = false;
    this.disabled = false;
    this.attributes = new Map();
    this.listeners = new Map();
  }
  setAttribute(key, value) { this.attributes.set(key, value); }
  addEventListener(type, handler) { this.listeners.set(type, handler); }
  removeEventListener(type, handler) {
    if (this.listeners.get(type) === handler) this.listeners.delete(type);
  }
  click() {
    if (!this.disabled) return this.listeners.get("click")?.();
  }
  set innerHTML(_) { throw new Error("Untrusted text must not use innerHTML"); }
}

function fixture(clipboard) {
  const nodes = {
    sourcePanel: new NodeStub("result-source"), sourceContent: new NodeStub(),
    resultPanel: new NodeStub(), resultText: new NodeStub(),
    toggleButton: new NodeStub(), copyButton: new NodeStub(), status: new NodeStub(),
  };
  const controls = mountResultControls({ ...nodes, clipboard, labels: {
    showSource: "Show source", hideSource: "Hide source", copied: "Copied", copyError: "Copy failed",
  } });
  return { nodes, controls };
}

test("source reveal toggles a read-only panel without hiding the result", () => {
  const { nodes, controls } = fixture();
  assert.equal(nodes.resultPanel.hidden, true);
  assert.equal(nodes.toggleButton.disabled, true);
  controls.setResult({ text: 'Xin chào <b>world</b>', sourceText: '<img src=x>' });
  assert.equal(nodes.sourceContent.textContent, '<img src=x>');
  assert.equal(nodes.resultText.textContent, 'Xin chào <b>world</b>');
  assert.equal(nodes.resultPanel.hidden, false);
  assert.equal(nodes.sourcePanel.hidden, true);
  assert.equal(nodes.toggleButton.attributes.get("aria-controls"), "result-source");
  nodes.toggleButton.click();
  assert.equal(nodes.sourcePanel.hidden, false);
  assert.equal(nodes.resultPanel.hidden, false);
  assert.equal(nodes.toggleButton.attributes.get("aria-expanded"), "true");
  assert.equal(nodes.toggleButton.textContent, "Hide source");
  nodes.toggleButton.click();
  assert.equal(nodes.sourcePanel.hidden, true);
  assert.equal(nodes.toggleButton.attributes.get("aria-expanded"), "false");
  assert.equal(nodes.toggleButton.textContent, "Show source");
});

test("copy writes the literal result only once, only after a click, and acknowledges completion", async () => {
  const writes = [];
  let resolve;
  const { nodes, controls } = fixture({
    writeText(value) {
      writes.push(value);
      return new Promise((done) => { resolve = done; });
    },
    readText() { throw new Error("must never read clipboard"); },
  });
  assert.equal(nodes.copyButton.disabled, true);
  nodes.copyButton.click();
  controls.setResult({ text: "  Chào bạn   ", sourceText: "Hello" });
  nodes.toggleButton.click();
  assert.deepEqual(writes, []);
  assert.equal(nodes.copyButton.disabled, false);
  const click = nodes.copyButton.click();
  assert.deepEqual(writes, ["  Chào bạn   "]);
  assert.equal(nodes.copyButton.disabled, true);
  nodes.copyButton.click();
  assert.equal(writes.length, 1);
  assert.equal(nodes.status.textContent, "");
  resolve();
  await click;
  assert.equal(nodes.status.textContent, "Copied");
  assert.equal(nodes.copyButton.disabled, false);
});

test("rejected and unavailable clipboard operations fail without a false success and are retryable", async () => {
  let attempts = 0;
  const { nodes, controls } = fixture({
    async writeText() { if (++attempts === 1) throw new Error("not permitted"); },
  });
  controls.setResult({ text: "one" });
  assert.equal(nodes.toggleButton.disabled, true);
  await nodes.copyButton.click();
  assert.equal(nodes.status.textContent, "Copy failed");
  assert.equal(nodes.copyButton.disabled, false);
  await nodes.copyButton.click();
  assert.equal(nodes.status.textContent, "Copied");
  const missing = fixture();
  missing.controls.setResult({ text: "one" });
  await missing.nodes.copyButton.click();
  assert.equal(missing.nodes.status.textContent, "Copy failed");
});

test("replacement and reset clear presentation and suppress stale clipboard feedback", async () => {
  let resolve;
  let writes = 0;
  const { nodes, controls } = fixture({
    writeText() { writes += 1; return new Promise((done) => { resolve = done; }); },
  });
  controls.setResult({ text: "old", sourceText: "old source" });
  nodes.toggleButton.click();
  const pending = nodes.copyButton.click();
  controls.setResult({ text: "new", sourceText: "new source" });
  assert.equal(nodes.sourcePanel.hidden, true);
  assert.equal(nodes.resultText.textContent, "new");
  assert.equal(nodes.copyButton.disabled, true);
  resolve();
  await pending;
  assert.equal(nodes.status.textContent, "");
  assert.equal(nodes.copyButton.disabled, false);
  controls.reset();
  assert.equal(nodes.resultPanel.hidden, true);
  assert.equal(nodes.resultText.textContent, "");
  assert.equal(nodes.sourceContent.textContent, "");
  controls.setResult({ text: " \n  ", sourceText: "source" });
  nodes.copyButton.click();
  assert.equal(writes, 1);
});

test("dispose removes listeners and a late rejection never updates the disposed view", async () => {
  let reject;
  const { nodes, controls } = fixture({
    writeText() { return new Promise((_, fail) => { reject = fail; }); },
  });
  controls.setResult({ text: "old", sourceText: "source" });
  const pending = nodes.copyButton.click();
  controls.dispose();
  reject(new Error("late"));
  await pending;
  assert.equal(nodes.status.textContent, "");
  assert.equal(nodes.toggleButton.listeners.size, 0);
  assert.equal(nodes.copyButton.listeners.size, 0);
  assert.equal(nodes.resultPanel.hidden, true);
});