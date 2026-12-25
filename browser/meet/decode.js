// Reads names out of what Meet's server sends the page. The format is undocumented, so nothing here
// relies on where a record sits: a record is known by its shape, at any depth.
//   person: 1 = "spaces/…/devices/…", 2 = full name, 29 = shown name, 4 = status, 7 = only on oneself
//   stream: 6 = the person's device id, 4 = the audio source's number as text (or 8.1 as a number)
(() => {
  const DEVICE = /^spaces\/[^/]+\/devices\/[^/]+$/;
  const utf8 = new TextDecoder("utf-8", { fatal: true });

  /** The fields of a protobuf message, or null when the bytes are not one. */
  function fields(b) {
    const out = [];
    let i = 0;
    const varint = () => {
      let v = 0, m = 1;
      for (let n = 0; n < 10; n++) {
        if (i >= b.length) return null;
        const x = b[i++];
        v += (x & 127) * m; // past 2^53 this loses digits: no field read here is that large
        if (x < 128) return v;
        m *= 128;
      }
      return null;
    };
    while (i < b.length) {
      const tag = varint();
      if (tag === null) return null;
      const f = Math.floor(tag / 8), w = tag % 8;
      if (f === 0) return null;
      if (w === 0) {
        const v = varint();
        if (v === null) return null;
        out.push({ f, v });
      } else if (w === 1 || w === 5) {
        i += w === 1 ? 8 : 4;
        if (i > b.length) return null;
      } else if (w === 2) {
        const n = varint();
        if (n === null || i + n > b.length) return null;
        out.push({ f, b: b.subarray(i, i + n) });
        i += n;
      } else return null;
    }
    return out;
  }

  const text = (m, f) => {
    const x = m.find((x) => x.f === f && x.b);
    if (!x) return null;
    try { return utf8.decode(x.b); } catch { return null; }
  };
  const num = (m, f) => m.find((x) => x.f === f && x.v !== undefined)?.v ?? null;

  /** Every person and audio source in the bytes: `{people: [{id, name, self, status}], sources: [{csrc, id}]}`. */
  function scan(bytes, out = { people: [], sources: [] }, depth = 0) {
    const m = depth < 16 && fields(bytes);
    if (!m) return out;
    const id = text(m, 1), device = text(m, 6);
    if (id && DEVICE.test(id)) {
      const name = text(m, 29) || text(m, 2);
      // 21: a screen share, listed under the person who shares
      if (name && !m.some((x) => x.f === 21))
        out.people.push({ id, name, self: m.some((x) => x.f === 7), status: num(m, 4) });
    }
    if (device && DEVICE.test(device) && num(m, 2) !== 2) {
      const inner = m.find((x) => x.f === 8 && x.b);
      const csrc = Number(text(m, 4)) || (inner && num(fields(inner.b) || [], 1));
      if (csrc) out.sources.push({ csrc, id: device });
    }
    for (const x of m) if (x.b && x.b.length > 8) scan(x.b, out, depth + 1);
    return out;
  }

  /** The bytes, unpacked when they are gzip or zlib. */
  async function unpack(b) {
    const kind = b[0] === 0x1f && b[1] === 0x8b ? "gzip" : b[0] === 0x78 && ((b[0] << 8) | b[1]) % 31 === 0 ? "deflate" : null;
    if (!kind) return b;
    const s = new Blob([b]).stream().pipeThrough(new DecompressionStream(kind));
    return new Uint8Array(await new Response(s).arrayBuffer());
  }

  globalThis.__femmeMeet = { scan, unpack };
})();
