// When the add-on takes over a newer version of itself: `node update.test.mjs`.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import vm from "node:vm";
const code = readFileSync(new URL("update.js", import.meta.url), "utf8");
const sha = (s) => createHash("sha256").update(s).digest("hex");

/** A released folder with this version. */
const folder = (version) => {
  const files = { "manifest.json": JSON.stringify({ version }), "hook.js": "the hook of " + version };
  const sums = Object.fromEntries(Object.entries(files).map(([f, s]) => [f, sha(s)]));
  return { ...files, "released.json": JSON.stringify({ version, files: sums }) };
};
/** The add-on at version `mine` over the folder `disk`, with `pages` as the answers of the open tabs. */
const addon = (mine, disk, pages = []) => {
  const a = { reloads: 0, made: 0, alarm: undefined };
  const chrome = {
    runtime: {
      onStartup: { addListener() {} }, reload: () => a.reloads++,
      getURL: (f) => f, getManifest: () => ({ version: mine }),
    },
    alarms: { get: async () => a.alarm, create: () => { a.made++; a.alarm = {}; }, onAlarm: { addListener: (f) => (a.look = f) } },
    tabs: { query: async () => pages.map((_, id) => ({ id })), sendMessage: async (id) => { if (pages[id] === null) throw Error("no receiver"); return pages[id]; } },
  };
  const fetch = async (f) => { if (!(f in disk)) throw Error("not found"); return { ok: true, arrayBuffer: async () => new TextEncoder().encode(disk[f]).buffer }; };
  a.wake = async () => { vm.runInNewContext(code, { chrome, fetch, crypto, TextDecoder, Uint8Array }); await new Promise((r) => setTimeout(r, 5)); };
  return a;
};
const taken = async (...of) => { const a = addon(...of); await a.wake(); a.look(); await new Promise((r) => setTimeout(r, 40)); return a.reloads; };

assert.equal(await taken("1.0.0", folder("1.0.0")), 0, "nothing new");
assert.equal(await taken("1.0.0", folder("1.0.1"), [null, null]), 1, "newer, and only other pages open");
assert.equal(await taken("1.0.0", folder("1.0.1"), [null, true]), 0, "a Meet or Teams page is open");
assert.equal(await taken("0.9.0", folder("0.10.0")), 1, "0.10 is above 0.9");
assert.equal(await taken("0.10.0", folder("0.9.0")), 0, "an older one");
assert.equal(await taken("0.10", folder("0.10.0")), 0, "the same, written shorter");
{ // half written
  const { "hook.js": _, ...missing } = folder("1.1.0");
  assert.equal(await taken("1.0.0", missing), 0, "a file is missing");
  assert.equal(await taken("1.0.0", { ...folder("1.1.0"), "hook.js": "the ho" }), 0, "a file is cut off");
  assert.equal(await taken("1.0.0", { ...folder("1.0.0"), "released.json": folder("1.1.0")["released.json"] }), 0, "the list came first");
  assert.equal(await taken("1.0.0", { ...folder("1.1.0"), "released.json": '{"version":"1.1' }), 0, "the list is cut off");
  const { "released.json": __, ...checkout } = folder("1.1.0");
  assert.equal(await taken("1.0.0", checkout), 0, "loaded from a checkout");
}
{ // woken again and again, as in every call: the alarm is set once and keeps its time
  const a = addon("1.0.0", folder("1.0.0"));
  for (let i = 0; i < 50; i++) await a.wake();
  assert.equal(a.made, 1);
}
console.log("ok");
