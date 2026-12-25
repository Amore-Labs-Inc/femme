// node browser/meet/call.test.mjs : when a Meet or Teams page says that a call is on. Runs the add-on's own
// files against stand-in pages; what they say goes through relay.js and background.js as in the browser.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { reads } from "./testing.mjs";
const vi = (n) => { const o = []; do { o.push((n % 128) | (n > 127 ? 128 : 0)); n = Math.floor(n / 128); } while (n); return o; };
const S = (f, x) => { const b = typeof x === "string" ? [...new TextEncoder().encode(x)] : x; return [...vi(f * 8 + 2), ...vi(b.length), ...b]; };
const N = (f, n) => [...vi(f * 8), ...vi(n)];
const src = (f) => readFileSync(new URL(f, import.meta.url), "utf8");
/** Meet's word on the user (`self`) or on somebody else. */
const says = (device, status, self = true) => Uint8Array.from(S(1, S(2, S(13, S(1, S(2, [...S(1, `spaces/t/devices/${device}`), ...S(2, "Secret Name"), ...N(4, status), ...(self ? S(7, N(1, 1)) : [])]))))));

function page(files, more = {}) {
  const { Response, settle } = reads();
  let now = 1.8e12; const timers = [], listeners = { message: [], pagehide: [] }, sent = [], hears = [];
  class PC extends EventTarget {
    connectionState = "connected";
    tracks = [];
    getReceivers() { return []; }
    getSenders() { return this.tracks.map((track) => ({ track })); }
    createDataChannel(label) { return Object.assign(new EventTarget(), { label }); }
  }
  // FEMME, not recording: it is asked, and what it gets is kept
  const femme = async (url, o = {}) => { sent.push([o.method ?? "GET", url, o.body ?? null]); return { ok: true, json: async () => ({ recording: false }) }; };
  const back = vm.createContext({ chrome: { runtime: { onMessage: { addListener: (f) => hears.push(f) } } }, fetch: femme, JSON, String, importScripts() {} });
  vm.runInContext(src("background.js"), back);
  const w = {
    RTCPeerConnection: PC, location: { origin: "x", pathname: "/abc-secret" }, performance: { now: () => now - 1.8e12, timeOrigin: 1.8e12 }, Date: { now: () => now },
    fetch: async () => new Response(""), addEventListener: (k, f) => listeners[k].push(f), crypto: globalThis.crypto,
    postMessage: (m) => { for (const f of listeners.message) f({ source: w, data: structuredClone(m) }); }, setInterval: (f, ms) => timers.push([f, ms]),
    Blob, Response, DecompressionStream, TextDecoder, Uint8Array, ArrayBuffer, atob, btoa, String, console, button: false, ...more,
  };
  w.document = { title: "Secret title", querySelectorAll: () => (w.button ? [{ textContent: " call_end " }] : []) };
  w.window = w; w.top = w; w.parent = w; vm.createContext(w);
  for (const f of files) vm.runInContext(src(f), w);
  // the relay lives in a world of its own
  const relay = vm.createContext({ window: w, location: w.location, addEventListener: w.addEventListener, chrome: { runtime: { onMessage: { addListener() {} }, sendMessage: async (m) => hears.forEach((f) => f(structuredClone(m))) } } });
  vm.runInContext(src("relay.js"), relay);
  return {
    w, sent, hide: () => listeners.pagehide.forEach((f) => f()),
    connect(state = "connected") { const pc = new w.RTCPeerConnection(); pc.connectionState = state; const c = Object.assign(new EventTarget(), { label: "collections" }); pc.dispatchEvent(Object.assign(new Event("datachannel"), { channel: c })); pc.collections = c; return pc; },
    async server(pc, b) { pc.collections.dispatchEvent(Object.assign(new Event("message"), { data: b.buffer })); await settle(); },
    async pass(s) { for (let i = 0; i < s; i++) { now += 1000; for (const [f, ms] of timers) if (ms === 1000) f(); } await settle(); },
    /** The calls FEMME was told of: [number of the call, on or over], without the repeats. */
    calls() {
      const ids = [], out = [];
      for (const [, url, body] of sent) {
        if (!url.endsWith("/call")) continue;
        const m = JSON.parse(body); if (!ids.includes(m.id)) ids.push(m.id);
        const x = `${ids.indexOf(m.id) + 1}${m.in ? " on" : " over"}`; if (out.at(-1) !== x) out.push(x);
      }
      return out;
    },
  };
}
const MEET = ["decode.js", "call.js", "hook.js"], TEAMS = ["call.js", "teams.js"];
const meet = () => page(MEET);
const joined = async () => { const p = meet(), pc = p.connect(); p.w.button = true; await p.server(pc, says(1, 1)); await p.pass(3); return [p, pc]; };

{ // an idle tab, and one with a preview and a connection but no word that the user is in
  const p = meet(); await p.pass(30); assert.deepEqual(p.sent, []);
  p.connect(); await p.pass(30); assert.deepEqual(p.calls(), []);
}
{ // waiting to be let in: connected, the hang-up button is there, others are in; then let in
  const p = meet(), pc = p.connect(); p.w.button = true;
  await p.server(pc, says(2, 1, false)); await p.server(pc, says(1, 2)); await p.pass(60);
  assert.deepEqual(p.calls(), []);
  await p.server(pc, says(1, 1)); await p.pass(3); assert.deepEqual(p.calls(), ["1 on"]);
}
{ // what FEMME gets: a random id and yes or no, no name, title or address; nothing about speakers while it does not record
  const [p] = await joined(); await p.pass(30);
  const calls = p.sent.filter(([, u]) => u.endsWith("/call"));
  for (const [how, url, body] of calls) { assert.equal(how, "POST"); assert.equal(url, "http://127.0.0.1:8178/call"); assert.deepEqual(Object.keys(JSON.parse(body)), ["id", "in", "share"]); assert.match(JSON.parse(body).id, /^[0-9a-f-]{36}$/); }
  assert.ok(calls.length >= 6 && calls.length <= 8, `${calls.length} beats in 33 s`);
  assert.ok(!JSON.stringify(p.sent).match(/secret/i)); assert.ok(p.sent.every(([how, u]) => u.endsWith("/call") || how === "GET"));
}
{ // a short reconnect is the same call, a long one is not
  const [p, pc] = await joined(); pc.connectionState = "closed"; await p.pass(6);
  const again = p.connect(); await p.pass(5); assert.deepEqual(p.calls(), ["1 on"]);
  again.connectionState = "failed"; await p.pass(12); assert.deepEqual(p.calls(), ["1 on", "1 over"]);
}
{ // leaving ends it at once; joining again is a new call, though the old join is said to have left only now
  const [p, pc] = await joined(); pc.connectionState = "closed"; p.w.button = false; await p.pass(1);
  assert.deepEqual(p.calls(), ["1 on", "1 over"]);
  const b = p.connect(); p.w.button = true; await p.pass(20); assert.deepEqual(p.calls(), ["1 on", "1 over"]); // waits to be let in again
  await p.server(b, says(7, 1)); await p.server(b, says(1, 6)); await p.pass(20); assert.deepEqual(p.calls(), ["1 on", "1 over", "2 on"]);
}
{ // removed by the host; and a tab that is closed
  const [p, pc] = await joined(); await p.server(pc, says(1, 7)); await p.pass(1); assert.deepEqual(p.calls(), ["1 on", "1 over"]);
  const [q] = await joined(); q.hide(); await q.pass(0); assert.deepEqual(q.calls(), ["1 on", "1 over"]);
}
{ // Teams: open without a call, ringing, lobby, connected, on hold, over, and called again
  const box = { call: null }, p = page(TEAMS, { msteamscalling: { deref: () => ({ callingService: { getActiveCall: () => box.call } }) } });
  await p.pass(20); p.connect(); await p.pass(20);
  const state = async (s) => { box.call = s === null ? null : { state: s, participants: [] }; await p.pass(3); return p.calls(); };
  for (const s of [1, 2, 9, 10]) assert.deepEqual(await state(s), []);
  assert.deepEqual(await state(3), ["1 on"]); assert.deepEqual(await state(5), ["1 on"]);
  assert.deepEqual(await state(null), ["1 on"]); assert.deepEqual(await state(3), ["1 on"]); // the object was gone for a moment
  assert.deepEqual(await state(7), ["1 on", "1 over"]); assert.deepEqual(await state(3), ["1 on", "1 over", "2 on"]);
}
{ // Teams' other frames, which have no connection of their own, keep quiet
  const p = page(TEAMS, { callingDebug: { observableCall: { state: 3, participants: [] } } }); await p.pass(20); assert.deepEqual(p.calls(), []);
}
{ // the screen is shared: said at once, and that it stopped too; a camera is no share, nor is a share that ended
  const track = (s, readyState = "live") => ({ kind: "video", readyState, getSettings: () => s });
  const teams = { callingDebug: { observableCall: { state: 3, participants: [] } } };
  const t = page(TEAMS, teams), pc2 = t.connect(); await t.pass(2);
  for (const [p, pc] of [await joined(), [t, pc2]]) {
    const last = () => JSON.parse(p.sent.filter(([, u]) => u.endsWith("/call")).at(-1)[2]);
    pc.tracks = [track({ width: 640 }), { kind: "audio", readyState: "live", getSettings: () => ({}) }, null]; await p.pass(6);
    assert.deepEqual([last().in, last().share], [true, false]);
    pc.tracks.push(track({ displaySurface: "monitor" })); await p.pass(1); assert.deepEqual([last().in, last().share], [true, true]);
    pc.tracks = [track({ displaySurface: "window" }, "ended")]; await p.pass(1); assert.deepEqual([last().in, last().share], [true, false]);
    assert.deepEqual(p.calls(), ["1 on"]);
  }
}
console.log("ok");
