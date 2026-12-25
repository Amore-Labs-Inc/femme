// node browser/meet/hook.test.mjs : a call of 50 people, 10 of them speaking, at most the three
// loudest passed on, and voice numbers that change hands. Runs hook.js against a stand-in page.
import assert from "node:assert";
import { gzipSync } from "node:zlib";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { reads } from "./testing.mjs";
const vi = (n) => { const o = []; do { o.push((n % 128) | (n > 127 ? 128 : 0)); n = Math.floor(n / 128); } while (n); return o; };
const S = (f, x) => { const b = typeof x === "string" ? [...new TextEncoder().encode(x)] : x; return [...vi(f * 8 + 2), ...vi(b.length), ...b]; };
const N = (f, n) => [...vi(f * 8), ...vi(n)];
const dev = (i) => `spaces/t/devices/${i}`;
const people = (l) => S(1, S(2, S(13, S(1, l.flatMap(([i, status]) => S(2, [...S(1, dev(i)), ...S(2, `Person ${i}`), ...N(4, status), ...(i === 0 ? S(7, N(1, 1)) : [])]))))));
const streams = (l) => S(1, S(2, S(3, l.flatMap(([csrc, i]) => S(2, [...N(2, 1), ...S(4, String(csrc)), ...S(6, dev(i))])))));

/** A page with one connection. `say(ms, voices)` lets time pass with those numbers audible. */
function page(sync) {
  const { Response, settle } = reads();
  let now = 1.8e12, told = null, heard = new Map();
  const timers = [];
  class PC extends EventTarget {
    connectionState = "connected";
    getReceivers() { return [{ track: { kind: "audio" }, getSynchronizationSources: () => [], getContributingSources: () => [...heard].map(([source, timestamp]) => ({ source, timestamp, audioLevel: 0.2 })) }]; }
    createDataChannel() { return new EventTarget(); }
  }
  const w = {
    RTCPeerConnection: PC, location: { origin: "x" }, performance: { now: () => now - 1.8e12 }, Date: { now: () => now },
    fetch: async () => new Response(Buffer.from(sync).toString("base64")),
    addEventListener() {}, crypto: globalThis.crypto, document: { querySelectorAll: () => [] }, 
    postMessage: (m) => { if (m.femmeMeet) told = structuredClone(m); }, setInterval: (f, ms) => timers.push([f, ms]),
    Blob, Response, DecompressionStream, TextDecoder, Uint8Array, ArrayBuffer, atob, btoa, String, console,
  };
  w.window = w; vm.createContext(w);
  for (const f of ["decode.js", "call.js", "hook.js"]) vm.runInContext(readFileSync(new URL(f, import.meta.url), "utf8"), w);
  const pc = new w.RTCPeerConnection(), channel = Object.assign(new EventTarget(), { label: "collections" });
  pc.dispatchEvent(Object.assign(new Event("datachannel"), { channel }));
  const all = new Map(); // every span as last told, as FEMME keeps them
  return {
    now: () => now, settle, all, told: () => told,
    async join() { await w.fetch("/$rpc/x/SyncMeetingSpaceCollections"); await settle(); },
    async server(...msgs) {
      channel.dispatchEvent(Object.assign(new Event("message"), { data: new Uint8Array(gzipSync(Uint8Array.from(msgs.flat()))).buffer }));
      await settle();
    },
    say(ms, voices) {
      for (let t = 0; t < ms; t += 100) {
        now += 100;
        for (const v of [...voices, 42]) heard.set(v, now);
        for (const [f, every] of timers) if (now % every === 0) f();
        for (const s of told?.spans ?? []) all.set(`${s.csrc}@${s.start}`, s);
      }
    },
  };
}
const at = (p, t) => [...p.all.values()].filter((s) => s.start <= t && s.end >= t).map((s) => s.id);

// 50 people there from the start, 10 speak in turns, three at a time
{
  const p = page(people([...Array(50).keys()].map((i) => [i, 1])));
  await p.join();
  await p.server(streams([...Array(10).keys()].map((k) => [100 + k, k + 1])));
  const truth = [];
  for (let r = 0; r < 60; r++) {
    // five want to speak: the server passes on three
    const who = [0, 3, 7, 1, 5].map((k) => (k + r) % 10).slice(0, 3);
    p.say(2000, who.map((k) => 100 + k));
    truth.push([p.now() - 1000, who.map((k) => dev(k + 1)).sort()]);
    p.say(1000, []);
  }
  p.say(1000, []);
  assert.equal(p.told().people.length, 50);
  assert.equal(p.told().people.filter((x) => x.self).length, 1);
  for (const [t, who] of truth) assert.deepEqual(at(p, t).sort(), who);
}

// numbers change hands: 7 is person 1's, then person 2's
for (const [what, before] of [["the message comes first", 0], ["the voice comes first", 1500], ["the message is 40 s late", 40000]]) {
  const p = page(people([[0, 1], [1, 1], [2, 1], [3, 1]]));
  await p.join();
  await p.server(streams([[7, 1], [8, 3]]));
  p.say(3000, [7, 8]); const first = p.now() - 1000;
  p.say(70000, []); // longer ago than a late message reaches
  p.say(before, [7]); const early = p.now() - 500;
  await p.server(streams([[7, 2]]));
  p.say(3000, [7]); const second = p.now() - 1000;
  p.say(1000, []);
  assert.deepEqual(at(p, first).sort(), [dev(1), dev(3)], what);
  if (before) assert.deepEqual(at(p, early), [null], what);
  const got = at(p, second);
  assert.ok(got.length === 1 && got[0] !== dev(1), `${what}: ${got}`);
  if (!before) assert.equal(got[0], dev(2));
}

// someone leaves, their number goes to a person whose message is late: named once it comes, never the old one
{
  const p = page(people([[0, 1], [1, 1], [2, 1]]));
  await p.join();
  await p.server(streams([[7, 1]]));
  p.say(2000, [7]); const first = p.now() - 1000;
  p.say(2000, []);
  await p.server(people([[1, 6]]));
  p.say(1000, [7]); const late = p.now() - 500;
  await p.server(streams([[7, 2]]));
  p.say(1500, [7]);
  assert.deepEqual(at(p, first), [null]); // said just before: it may have been the new one already
  assert.deepEqual(at(p, late), [dev(2)]);
}
// a voice whose owner is never told stays without a name
{
  const p = page(people([[0, 1]]));
  await p.join();
  p.say(3000, [99]);
  assert.deepEqual(at(p, p.now() - 1500), [null]);
}
console.log("ok");
