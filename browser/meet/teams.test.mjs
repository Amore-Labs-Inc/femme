// node browser/meet/teams.test.mjs : a pretend Teams page with its call object, its mixed sound and
// numbers that change hands. All names are made up.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

/** One person of the call, as Teams' own object shows them. */
const person = (n, sources, more = {}) => ({ id: `8:p${n}`, displayName: `Person ${n}`, state: 4, sources, hasAudioSource(x) { return this.sources.includes(x); }, ...more });

function page(call, { level, frame } = {}) {
  let now = 1.8e12, told = null;
  const timers = [], heard = new Map(), all = new Map();
  class PC extends EventTarget {
    connectionState = "connected";
    getReceivers() { return [{ track: { kind: "audio" }, getSynchronizationSources: () => [], getContributingSources: () => [...heard].map(([source, timestamp]) => ({ source, timestamp, ...(level === undefined ? {} : { audioLevel: level }) })) }]; }
    createDataChannel(label) { return Object.assign(new EventTarget(), { label }); }
  }
  const w = {
    RTCPeerConnection: PC, location: { origin: "x" }, performance: { now: () => now - 1.8e12, timeOrigin: 1.8e12 }, Date: { now: () => now },
    addEventListener() {}, crypto: globalThis.crypto, document: { querySelectorAll: () => [] }, 
    postMessage: (m) => { if (m.femmeMeet) told = structuredClone(m); }, setInterval: (f, ms) => timers.push([f, ms]), TextDecoder, ArrayBuffer,
  };
  w.window = w; w.top = w; w.parent = w;
  const box = { call };
  if (frame) w.parent = { callingDebug: { get observableCall() { return box.call; } } };
  else w.msteamscalling = { deref: () => ({ callingService: { getActiveCall: () => box.call } }) };
  vm.createContext(w);
  for (const f of ["call.js", "teams.js"]) vm.runInContext(readFileSync(new URL(f, import.meta.url), "utf8"), w);
  const pc = new w.RTCPeerConnection();
  return {
    now: () => now, told: () => told, all, box, channel: (l) => pc.createDataChannel(l),
    say(ms, voices) {
      for (let t = 0; t < ms; t += 100) {
        now += 100;
        for (const v of voices) heard.set(v, now);
        for (const [f, every] of timers) if (now % every === 0) f();
        for (const s of told?.spans ?? []) all.set(`${told.call}|${s.csrc}@${s.start}`, s);
      }
    },
  };
}
const at = (p, t) => [...p.all.values()].filter((s) => s.start <= t && s.end >= t).map((s) => s.id);
const call = (...participants) => ({ state: 3, participants, localSignalingParticipant: { displayName: "Me Demo" } });

// 50 people, 10 speak in turns, five at once; Teams gives no sound level. Every voice has its name
for (const how of [{}, { frame: true }, { level: 0.2 }]) {
  const p = page(call(...Array.from({ length: 50 }, (_, i) => person(i, [100 + i]))), how), truth = [];
  for (let r = 0; r < 40; r++) {
    const who = [0, 3, 7, 1, 5].map((k) => (k + r) % 10);
    p.say(2000, who.map((k) => 100 + k));
    truth.push([p.now() - 1000, who.map((k) => `8:p${k}`).sort()]);
    p.say(1000, []);
  }
  p.say(1000, []);
  assert.equal(p.told().people.length, 51);
  assert.deepEqual(p.told().people.filter((x) => x.self).map((x) => x.name), ["Me Demo"]);
  for (const [t, who] of truth) assert.deepEqual(at(p, t).sort(), who);
  assert.equal(p.told().health.bad, 0);
}
// a level that says silence is no voice
{ const p = page(call(person(1, [7])), { level: 0.001 }); p.say(2000, [7]); assert.equal(p.told().spans.length, 0); }

// number 7 is person 1's, then person 2's; Teams' object follows at once, or late
for (const late of [0, 1500, 40000]) {
  const a = person(1, [7]), b = person(2, [8]), p = page(call(a, b));
  p.say(2000, [7]); const first = p.now() - 1000; p.say(3000, []);
  const change = () => { a.sources = []; b.sources = [8, 7]; };
  if (!late) change();
  p.say(late || 1000, [7]); const second = p.now() - 500;
  change(); p.say(1500, [7]); p.say(1000, []);
  assert.ok(!at(p, second).includes("8:p1"), `${late}: the old name on the new voice`);
  assert.ok(at(p, first).every((x) => x === "8:p1" || x === null), `${late}: the first voice`);
  assert.deepEqual(at(p, p.now() - 1500), ["8:p2"], `${late}: the new voice, once known`);
}
// a source of nobody, of two people, or of somebody in the lobby: no name
{ const p = page(call(person(1, [7]))); p.say(2000, [9]); assert.deepEqual(at(p, p.now() - 1000), [null]); }
{ const p = page(call(person(1, [7]), person(2, [7]))); p.say(2000, [7]); assert.deepEqual(at(p, p.now() - 1000), [null]); }
{ const p = page(call(person(1, [7], { state: 7 }))); p.say(2000, [7]); assert.deepEqual(at(p, p.now() - 1000), [null]); assert.equal(p.told().people.length, 1); }
// the name comes a little after the voice; and only the media streams say whose it is
{ const a = person(1, []), p = page(call(a)); p.say(1500, [7]); a.sources = [7]; p.say(1500, [7]); assert.ok(at(p, p.now() - 2500).includes("8:p1")); }
{ const a = { id: "8:p1", displayName: "Person 1", endpoints: { endpointDetails: { e: { mediaStreams: [{ type: "audio", sourceId: 7 }] } } } }, p = page(call(a)); p.say(2000, [7]); assert.deepEqual(at(p, p.now() - 1000), ["8:p1"]); }
// an object that throws, or none at all: unknown, and the page goes on
{ const p = page(call({ id: "8:p1", displayName: "Person 1", hasAudioSource() { throw new Error("x"); } })); p.say(2000, [7]); assert.deepEqual(at(p, p.now() - 1000), [null]); assert.ok(p.told().health.bad > 0); }
// (no sound and no call: nothing is said; a call whose object is not where we look: that is said)
{ const p = page(null); p.say(2000, []); assert.equal(p.told(), null); p.say(2000, [7]); assert.equal(p.told().health.blind, "no call object"); assert.deepEqual(at(p, p.now() - 1000), [null]);
  p.box.call = call(person(1, [7])); p.say(2000, [7]); assert.equal(p.told().health.blind, null); assert.deepEqual(at(p, p.now() - 500), ["8:p1"]); assert.ok(p.told().call.endsWith("-1")); }
{ const p = page(call({ id: "8:p1", displayName: "Person 1" })); p.say(2000, [7]); assert.equal(p.told().health.blind, "no source lookup"); }
{ const p = page(call()); p.say(2000, [7]); assert.equal(p.told().health.blind, null, "nobody else is there yet"); }
// another call in the same tab numbers its sources anew
{
  const p = page(call(person(1, [7]))); p.say(2000, [7]); const one = p.told().call, t1 = p.now() - 1000;
  p.box.call = call(person(2, [7])); p.say(2000, [7]);
  assert.notEqual(p.told().call, one); assert.deepEqual(at(p, t1), ["8:p1"]); assert.deepEqual(at(p, p.now() - 1000), ["8:p2"]);
}
// Teams' own loudest speaker is kept for a check, never as a name
{
  const p = page(call(person(1, [7]))), c = p.channel("main-channel"), text = new TextEncoder().encode('\x01\x02\x03[{"type":"dsh","history":[7,8]}]');
  c.dispatchEvent(Object.assign(new Event("message"), { data: text.buffer })); p.say(1000, []);
  assert.equal(p.told().health.dominant[1], 7); assert.equal(p.told().spans.length, 0);
}
console.log("ok");
