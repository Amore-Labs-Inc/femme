// Runs inside the Meet page, before Meet's own code. It only listens: which audio source is heard on
// Meet's connection (its CSRC) and which person the server says that source is. It changes nothing in
// the call. Once a second it hands the last minute to relay.js, which drops it unless FEMME records.
(() => {
  const { scan, unpack } = globalThis.__femmeMeet;
  delete globalThis.__femmeMeet;
  const inCall = globalThis.__femmeCall();
  delete globalThis.__femmeCall;
  const JOINED = 1; // Meet's own word on a person who is in the call, not waiting to be let in
  const LOUDEST = 42; // Meet's marker for "the loudest", not a person
  const LEVEL = 0.01; // quieter than this is not speech
  const HOLD = 400; // ms without sound that end a span
  const LATE = 10_000; // ms a name may come after the voice
  // spans are repeated this long, so a lost message loses nothing, and a late one still corrects them:
  // Meet has been seen to say up to a minute late that somebody left
  const KEEP = 60_000;

  const pcs = new Set(), people = new Map(), sources = new Map(), owners = new Map(), seen = new Map();
  let spans = [], heard = 0, named = 0, bad = 0, ticks = 0;
  // for finding out afterwards why names were missing: what the channels carried, the first messages
  // as they came, and what the receivers show. All of it stays on this computer.
  const channels = {}, raw = [];
  let rawSize = 0;
  let me = null; // the user in the call, as Meet's server says it: {id, status}

  /** The server says source `csrc` is person `id` now. Meet gives a number to someone else later on. */
  function owner(csrc, id) {
    const was = owners.get(csrc), now = Date.now();
    sources.set(csrc, id);
    owners.set(csrc, id);
    for (const x of spans) {
      if (x.csrc !== csrc) continue;
      // the message can come long after the change itself: what the old owner is said to have
      // spoken in the last minute may be the new one's, and no name is better than a wrong one
      if (was && was !== id && x.id === was) x.id = null, x.unsure = true;
      // a number nobody had: the voice just heard on it is theirs
      else if (!x.id && !x.unsure && now - x.start < LATE) x.id = id;
    }
  }

  function learn(bytes, from) {
    if (rawSize + bytes.length < 60_000) {
      rawSize += bytes.length;
      raw.push([Date.now(), from, btoa(String.fromCharCode(...bytes.subarray(0, 20_000)))]);
    }
    unpack(bytes).then((b) => {
      const r = scan(b);
      for (const p of r.people) {
        people.set(p.id, { ...p, self: p.self || people.get(p.id)?.self || false });
        // an earlier join of theirs may be said to have left after the new one began
        if (people.get(p.id).self && p.status !== null && (p.status === JOINED || !me || me.id === p.id)) me = { id: p.id, status: p.status };
        if (p.status === 6 || p.status === 7) // left, or removed: their number is free for another
          for (const [csrc, id] of sources) if (id === p.id) sources.delete(csrc);
      }
      for (const s of r.sources) owner(s.csrc, s.id);
    }).catch(() => { bad++; });
  }

  function listen(channel) {
    channels[channel.label] ??= 0;
    channel.addEventListener("message", () => { channels[channel.label]++; });
    if (channel.label !== "collections") return;
    channel.addEventListener("message", async (e) => {
      const d = e.data instanceof Blob ? await e.data.arrayBuffer() : e.data;
      if (d instanceof ArrayBuffer) learn(new Uint8Array(d), "channel");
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
        learn(Uint8Array.from(atob(t.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0)), "sync");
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
          const id = sources.get(s.source) ?? null;
          // a span is one person's: whoever had the number when it was heard, not who has it later
          if (open && at - open.end <= HOLD && (open.id === id || open.unsure)) open.end = Math.max(open.end, at);
          else spans.push({ csrc: s.source, id, start: at, end: at });
        }
      }
    }
  }

  function tell() {
    const now = Date.now();
    spans = spans.filter((x) => now - x.end < KEEP);
    if (!pcs.size && !people.size) return;
    const receivers = [];
    for (const pc of pcs)
      for (const r of pc.connectionState === "closed" ? [] : pc.getReceivers())
        if (r.track?.kind === "audio")
          receivers.push({ muted: r.track.muted, ssrc: r.getSynchronizationSources().map((s) => [s.source, s.audioLevel ?? null]), csrc: r.getContributingSources().map((s) => [s.source, s.audioLevel ?? null]) });
    // health: sound is heard but no source is named. FEMME then writes "unknown", never a guess
    const health = { heard, named, bad, connections: pcs.size, channels, receivers };
    if (ticks++ % 30 === 0) health.raw = raw;
    window.postMessage({ femmeMeet: 1, now, people: [...people.values()], sources: [...sources], spans, health }, location.origin);
  }
  /** In the call: connected, and let in. The page shows its hang-up button to somebody who waits to
   *  be let in too, so that button alone says nothing; without it and a connection the call is over. */
  function call() {
    const live = [...pcs].some((pc) => pc.connectionState === "connected");
    const button = () => [...document.querySelectorAll("i")].some((i) => i.textContent.trim() === "call_end");
    const state = live && me?.status === JOINED ? true : me?.status === 6 || me?.status === 7 || (!live && !button()) ? false : null;
    // the next join is told anew: the old word on it would take a waiting room for a call
    if (!inCall(state, pcs) && !live) me = null;
  }
  // ponytail: a hidden tab silent for 30 s polls once a second, so the first word after a long silence
  // starts up to 1 s late; the join moves it back to where the sound starts in the recording
  setInterval(poll, 100);
  setInterval(tell, 1000);
  setInterval(call, 1000);
})();
