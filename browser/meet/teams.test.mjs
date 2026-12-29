// node browser/meet/teams.test.mjs : a pretend Teams page with its call object, its mixed sound and
// numbers that change hands. All names are made up.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

/** One person of the call, as Teams' own object shows them. */
const person = (n, sources, more = {}) => ({ id: `8:p${n}`, displayName: `Person ${n}`, state: 4, sources, hasAudioSource(x) { return this.sources.includes(x); }, ...more });

function page(call, { level, frame } = {}) {
  let now = 1.8e12, told = null, energy = 0, mixed = 0;
  const timers = [], heard = new Map(), all = new Map();
  class PC extends EventTarget {
    connectionState = "connected";
    receivers = [{ track: { kind: "audio" }, getSynchronizationSources: () => (mixed ? [{ source: 1, audioLevel: mixed, timestamp: now }] : []), getContributingSources: () => [...heard].map(([source, timestamp]) => ({ source, timestamp, ...(level === undefined ? {} : { audioLevel: level }) })), getStats: () => ({ then: (f) => f([{ type: "inbound-rtp", packetsReceived: 5, totalAudioEnergy: energy }]) }) }]; // the same ones each time, as in a browser
    getReceivers() { return this.receivers; }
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
    now: () => now, told: () => told, all, box, channel: (l) => pc.createDataChannel(l), other: () => new w.RTCPeerConnection(), play: (e) => { energy += e; }, mix: (l) => { mixed = l; },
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
// Teams' own loudest speaker: told apart from the voices, with the person whose audio number it is
const packed = (json, before = "\x01\x02\x03") => new TextEncoder().encode(before + json).buffer;
const talk = (c, json, before) => c.dispatchEvent(Object.assign(new Event("message"), { data: packed(json, before) }));
const dsh = (...n) => JSON.stringify([{ type: "dsh", history: n }]);
{
  const a = person(1, [7]), b = person(2, []), p = page(call(a, b)), c = p.channel("main-channel");
  talk(c, dsh(7, 8)); const t = p.now(); p.say(1000, []);
  assert.deepEqual(p.told().loud, [[t, 7, "8:p1"]]); assert.equal(p.told().spans.length, 0, "never as a voice");
  talk(c, dsh(7, 8)); p.say(1000, []); assert.equal(p.told().loud.length, 1, "only changes");
  // whose number it is comes later; one that is nobody's, or two people's, has no name
  talk(c, dsh(8, 7)); p.say(1000, []); assert.equal(p.told().loud.at(-1)[2], null);
  b.sources = [8]; p.say(1000, []); assert.equal(p.told().loud.at(-1)[2], "8:p2");
  talk(c, dsh(9)); p.say(1000, []); assert.equal(p.told().loud.at(-1)[2], null);
  a.sources = [7, 10]; b.sources = [8, 10]; talk(c, dsh(10)); p.say(1000, []); assert.equal(p.told().loud.at(-1)[2], null);
  // an empty history is nobody; the last word stays told however old it is
  talk(c, dsh()); p.say(70_000, []); assert.deepEqual(p.told().loud.map((x) => x.slice(1)), [[null, null]]);
  assert.equal(p.told().health.bad, 0);
}
// the loudest number goes to somebody else, and Teams says nothing new as the number is the same: the
// new person never has the old name, also when the first one had left before, or the object is late
const whoAt = (p, t) => p.kept.filter((x) => x[0] <= t).at(-1)?.[2] ?? null;
for (const gone of [0, 20_000]) for (const again of [false, true]) {
  const a = person(1, [7]), b = person(2, [8]), p = page(call(a, b)), c = p.channel("main-channel"), kept = new Map();
  const go = (ms) => { for (; ms > 0; ms -= 1000) { p.say(1000, []); for (const x of p.told().loud) kept.set(x[0], x); } p.kept = [...kept.values()].sort((x, y) => x[0] - y[0]); };
  talk(c, dsh(7)); go(100_000); const first = p.now() - 90_000;
  if (gone) a.sources = [], go(gone);
  const change = p.now(); a.sources = []; b.sources = [8, 7]; if (again) talk(c, dsh(7)); go(30_000);
  assert.equal(whoAt(p, first), "8:p1", "what was said long before keeps its person");
  for (let t = change - 50_000; t < change; t += 500) assert.equal(whoAt(p, t), null, "the last minute is nobody's");
  assert.equal(whoAt(p, p.now() - 5000), "8:p2", "then the new one's");
  assert.equal(p.told().health.bad, 0);
}
// Teams' list has the person much later than the number: named from then on, not before
{
  const a = person(1, []), p = page(call(a)), c = p.channel("main-channel");
  talk(c, dsh(7)); p.say(30_000, []); a.sources = [7]; p.say(3000, []);
  assert.deepEqual(p.told().loud.map((x) => x[2]), [null, "8:p1"]);
}
// the call's own sound is told while there is some: enough energy in a second, not a faint noise
{
  const p = page(call(person(1, [7]))); p.say(3000, []); assert.equal(p.told().health.heard, 0);
  p.play(0.00001); p.say(1000, []); assert.equal(p.told().health.heard, 0, "a faint noise");
  p.play(0.001); p.say(1000, []); const t = p.told().health.heard; assert.ok(p.now() - t <= 1000);
  p.say(5000, []); assert.equal(p.told().health.heard, t, "silent again"); assert.equal(p.told().health.receivers[0].packets, 5);
}
// from when to when the call had sound, whoever it was
{
  const p = page(call(person(1, [7]))); p.say(1000, []); assert.deepEqual(p.told().sound, []);
  p.mix(0.2); const t = p.now(); p.say(3000, []); p.mix(0.001); p.say(2000, []); p.mix(0.2); p.say(1000, []);
  assert.deepEqual(p.told().sound.map((x) => x.map((y) => y - t)), [[100, 3000], [5100, 6000]]);
  p.mix(0); p.say(61_000, []); assert.deepEqual(p.told().sound, []);
}
// two calls, one on hold, both say who is loudest: their numbers may be the same, so it is nobody's
{
  const p = page(call(person(1, [7]))), one = p.channel("main-channel"), held = p.other(), two = held.createDataChannel("main-channel");
  talk(one, dsh(7)); p.say(1000, []); assert.equal(p.told().loud.at(-1)[2], "8:p1");
  talk(two, dsh(7)); p.say(2000, []); assert.equal(p.told().loud.at(-1)[2], null);
  talk(two, dsh(9)); talk(two, dsh(7)); p.say(12_000, []); assert.equal(p.told().loud.at(-1)[2], null); assert.ok(p.told().health.whose["two calls"] > 0);
  held.connectionState = "closed"; held.dispatchEvent(new Event("connectionstatechange")); talk(one, dsh(8)); talk(one, dsh(7)); p.say(1000, []);
  assert.equal(p.told().loud.at(-1)[2], "8:p1", "one call again"); assert.equal(p.told().health.bad, 0);
}
// somebody leaves: the number is nobody's from then on
{
  const a = person(1, [7]), p = page(call(a, person(2, [8]))), c = p.channel("main-channel");
  talk(c, dsh(7)); p.say(3000, []); p.box.call.participants.shift(); p.say(3000, []);
  assert.deepEqual(p.told().loud.map((x) => x[2]), ["8:p1", null]);
}
// the first bytes may look like JSON; other messages are counted by kind, are no error, and none of
// what they say is told
{
  const p = page(call(person(1, [7]))), c = p.channel("main-channel");
  talk(c, dsh(7), "\x01[\x02{"); p.say(1000, []); assert.equal(p.told().loud[0][2], "8:p1");
  talk(c, '{"results":[{"text":"a made-up secret"}]}'); talk(c, '[{"type":"x"}]'); talk(c, "\x05\x06"); talk(c, '{"a":"' + "b".repeat(600) + '"}'); talk(c, '[{"type":"dsh","history":[7');
  p.say(1000, []);
  assert.deepEqual(p.told().health.kinds, { "{ short": 1, "[ short": 1, "- short": 1, "{ long": 1, "dsh [ short": 1 });
  assert.equal(p.told().health.bad, 0); assert.ok(!JSON.stringify(p.told()).includes("secret"));
}
// how often a number found its person, and why not, is counted once each
{
  const list = (n, ...m) => ({ id: `8:p${n}`, displayName: `Person ${n}`, endpoints: { endpointDetails: [{ mediaStreams: m.map(([type, sourceId]) => ({ type, sourceId })) }] } });
  const count = (people, n) => { const p = page(call(...people)); talk(p.channel("main-channel"), dsh(n)); p.say(15_000, []); assert.equal(p.told().health.bad, 0); return p.told().health.whose; };
  const both = [list(1, ["audio", 7], ["video", 8]), list(2, ["audio", 9], ["audio", 10]), list(3, ["audio", 10])];
  assert.deepEqual(count(both, 7), { found: 1 });
  assert.deepEqual(count(both, 8), { "another kind of stream": 1 });
  assert.deepEqual(count(both, 10), { "two with it": 1 });
  assert.deepEqual(count(both, 11), { "no stream with it": 1 });
  assert.deepEqual(count([list(1)], 7), { "no media list": 1 });
  assert.deepEqual(count([], 7), { "nobody there": 1 });
}
// which number the call object gives to whom is told as it stands there
{
  const a = { id: "8:p1", displayName: "Person 1", endpoints: { endpointDetails: { e: { mediaStreams: [{ type: "audio", sourceId: 7 }, { type: "video", sourceId: 8 }] } } } }, p = page(call(a));
  p.say(1000, []); assert.deepEqual(p.told().health.streams, [[7, "8:p1"]]);
}
console.log("ok");
