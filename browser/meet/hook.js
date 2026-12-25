// Runs inside the Meet page, before Meet's own code. It only listens: which audio source is heard on
// Meet's connection (its CSRC) and which person the server says that source is. It changes nothing in
// the call. Once a second it hands the last minute to relay.js, which drops it unless FEMME records.
(() => {
  const { scan, unpack } = globalThis.__femmeMeet;
  delete globalThis.__femmeMeet;
  const LOUDEST = 42; // Meet's marker for "the loudest", not a person
  const LEVEL = 0.01; // quieter than this is not speech
  const HOLD = 400; // ms without sound that end a span
  const KEEP = 60_000; // spans are repeated this long, so a lost message loses nothing

  const pcs = new Set(), people = new Map(), sources = new Map(), seen = new Map();
  let spans = [], heard = 0, named = 0, bad = 0;

  function learn(bytes) {
    unpack(bytes).then((b) => {
      const r = scan(b);
      for (const p of r.people) people.set(p.id, { ...p, self: p.self || people.get(p.id)?.self || false });
      for (const s of r.sources) sources.set(s.csrc, s.id);
    }).catch(() => { bad++; });
  }

  function listen(channel) {
    if (channel.label !== "collections") return;
    channel.addEventListener("message", async (e) => {
      const d = e.data instanceof Blob ? await e.data.arrayBuffer() : e.data;
      if (d instanceof ArrayBuffer) learn(new Uint8Array(d));
    });
  }

  const Native = window.RTCPeerConnection;
  window.RTCPeerConnection = new Proxy(Native, {
    construct(target, args, self) {
      const pc = Reflect.construct(target, args, self);
      pcs.add(pc);
      pc.addEventListener("datachannel", (e) => listen(e.channel));
      pc.addEventListener("connectionstatechange", () => { if (pc.connectionState === "closed") pcs.delete(pc); });
      return pc;
    },
  });
  const create = Native.prototype.createDataChannel;
  Native.prototype.createDataChannel = function (...a) {
    const c = create.apply(this, a);
    listen(c);
    return c;
  };

  // who was there before we came is only in this answer, never on the channel
  const fetch0 = window.fetch;
  window.fetch = function (...a) {
    const p = fetch0.apply(this, a);
    const url = String(a[0]?.url ?? a[0]);
    if (url.includes("SyncMeetingSpaceCollections"))
      p.then(async (r) => {
        const t = (await r.clone().text()).trim();
        learn(Uint8Array.from(atob(t.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0)));
      }).catch(() => { bad++; });
    return p;
  };

  /** A source's time as wall clock ms: Chromium gives that already, the standard says page time. */
  const wallOf = (t) => (t > 1e11 ? t : Date.now() - performance.now() + t);

  function poll() {
    const wall = Date.now();
    for (const pc of pcs) {
      if (pc.connectionState === "closed") { pcs.delete(pc); continue; }
      for (const r of pc.getReceivers()) {
        if (r.track?.kind !== "audio") continue;
        for (const s of r.getSynchronizationSources())
          if ((s.audioLevel ?? 0) >= LEVEL && wall - wallOf(s.timestamp) < 1000) heard = wall;
        for (const s of r.getContributingSources()) {
          // an entry stays for 10 s after the voice: only one whose time moved on is heard now
          if (s.source === LOUDEST || (s.audioLevel ?? 0) < LEVEL || seen.get(s.source) === s.timestamp) continue;
          seen.set(s.source, s.timestamp);
          const at = wallOf(s.timestamp);
          named = wall;
          const open = spans.findLast((x) => x.csrc === s.source);
          if (open && at - open.end <= HOLD) open.end = Math.max(open.end, at);
          else spans.push({ csrc: s.source, start: at, end: at });
        }
      }
    }
  }

  function tell() {
    const now = Date.now();
    spans = spans.filter((x) => now - x.end < KEEP);
    if (!pcs.size && !people.size) return;
    // health: sound is heard but no source is named. FEMME then writes "unknown", never a guess
    const health = { heard, named, bad, connections: pcs.size };
    window.postMessage({ femmeMeet: 1, now, people: [...people.values()], sources: [...sources], spans, health }, location.origin);
  }
  // ponytail: a hidden tab silent for 30 s polls once a second, so the first word after a long silence
  // starts up to 1 s late; the join moves it back to where the sound starts in the recording
  setInterval(poll, 100);
  setInterval(tell, 1000);
})();
