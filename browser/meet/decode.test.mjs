// node browser/meet/decode.test.mjs
import assert from "node:assert";
import { gzipSync, deflateSync } from "node:zlib";
import "./decode.js";
const { scan, unpack } = globalThis.__femmeMeet;
const vi = (n) => { const o = []; do { o.push((n % 128) | (n > 127 ? 128 : 0)); n = Math.floor(n / 128); } while (n); return o; };
const S = (f, x) => { const b = typeof x === "string" ? [...new TextEncoder().encode(x)] : x; return [...vi(f * 8 + 2), ...vi(b.length), ...b]; };
const N = (f, n) => [...vi(f * 8), ...vi(n)];
const a = "spaces/x/devices/1", b = "spaces/x/devices/2";
const msg = Uint8Array.from(S(1, S(2, [
  ...S(13, S(1, [...S(2, [...S(1, a), ...S(2, "Ayşe Örnek"), ...N(4, 1)]), ...S(2, [...S(1, b), ...S(2, "Full"), ...S(29, "Shown"), ...S(7, [8, 1])]),
    ...S(2, [...S(1, "spaces/x/devices/3"), ...S(2, "Share"), ...S(21, a)])])),
  ...S(3, [...S(2, [...N(2, 1), ...S(4, "3000000001"), ...S(6, a)]), ...S(2, [...N(2, 1), ...S(6, b), ...S(8, N(1, 77))]), ...S(2, [...N(2, 2), ...S(4, "9"), ...S(6, b)])]),
])));
for (const packed of [msg, gzipSync(msg), deflateSync(msg)]) {
  const r = scan(await unpack(new Uint8Array(packed)));
  assert.deepEqual(r.people, [{ id: a, name: "Ayşe Örnek", self: false, status: 1 }, { id: b, name: "Shown", self: true, status: null }]);
  assert.deepEqual(r.sources, [{ csrc: 3000000001, id: a }, { csrc: 77, id: b }]);
}
for (let i = 0; i < 2000; i++) scan(crypto.getRandomValues(new Uint8Array(200))); // noise never throws
console.log("ok");
