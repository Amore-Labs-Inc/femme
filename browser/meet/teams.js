// Runs inside the Teams page, before Teams' own code, and does for Teams what hook.js does for Meet:
// it only listens. The others arrive as one mix; each packet names the sources that are in it (its
// CSRC), and Teams' own call object knows which participant has which source. It reads both, changes
// nothing in the call, and once a second hands the last minute to relay.js, in hook.js' format.
(() => {
  const LEVEL = 0.01; // quieter than this is not speech; Teams often gives no level at all
  const HOLD = 400; // ms without sound that end a span
  const LATE = 10_000; // ms a name may come after the voice
  const KEEP = 60_000; // spans are repeated, and can still be corrected, this long
  const LOBBY = 7; // participant.state: waits to be let in

  const inCall = globalThis.__femmeCall();
  delete globalThis.__femmeCall;
  const pcs = new Set(), people = new Map(), owners = new Map(), seen = new Map(), channels = {};
  let spans = [], sound = 0, heard = 0, named = 0, bad = 0, call = null, calls = 0;
  const changes = []; // [when, source, from, to]: how late Teams says that a number is another's now
  let dominant = null; // Teams' own word on who is loudest: kept to check ours afterwards, never used as a name

  const quiet = (f, otherwise) => { try { return f() ?? otherwise; } catch { bad++; return otherwise; } };
  const items = (v) => (!v ? [] : typeof v[Symbol.iterator] === "function" ? [...(v instanceof Map ? v.values() : v)] : Object.values(v));

  /** Why no name can come, when none can: Teams' page is not as we know it. Else null. */
  function blind(there) {
    if (!call) return "no call object";
    const known = there.some((p) => quiet(() => typeof p.hasAudioSource === "function" || items(p.endpoints?.endpointDetails).length > 0, false));
    return there.length && !known ? "no source lookup" : null;
  }

  /** Teams' object of the call that is on, from this frame or the page around it. */
  function current() {
    for (const w of new Set([window, window.parent, window.top])) {
      try {
        const c = w.msteamscalling?.deref?.()?.callingService?.getActiveCall?.() ?? w.callingDebug?.observableCall;
        if (c) return c;
      } catch { /* another site's frame */ }
    }
    return null;
  }

  const has = (p, csrc) =>
    quiet(() => p.hasAudioSource?.(csrc) === true, false) ||
    quiet(() => items(p.endpoints?.endpointDetails).some((d) =>
      items(d?.mediaStreams).some((m) => m?.type === "audio" && Number(m.sourceId) === csrc)), false);

  /** Who has source `csrc` now: nobody when it is nobody's, or more than one person's. */
  function ownerOf(csrc, there) {
    const who = there.filter((p) => has(p, csrc));
    return who.length === 1 ? who[0].id : null;
  }

  /** Source `csrc` is person `id`'s now. Another person's before: see hook.js, the same rule. */
  function owner(csrc, id, now) {
    const was = owners.get(csrc);
    if (!id || was === id) return;
    owners.set(csrc, id);
    if (was && changes.length < 200) changes.push([now, csrc, was, id]);
    for (const x of spans) {
      if (x.csrc !== csrc) continue;
      if (was && x.id === was) x.id = null, x.unsure = true;
      else if (!x.id && !x.unsure && now - x.start < LATE) x.id = id;
    }
  }

  function participants() {
    const c = current();
    if (c !== call && c) {
      // another call: its sources are numbered anew
      if (call) tell(), spans = [], people.clear(), owners.clear(), seen.clear(), dominant = null;
      call = c;
      calls++;
    }
    if (!c) return [];
    const there = quiet(() => items(c.participants), []).filter((p) => p?.id && quiet(() => p.state, 0) !== LOBBY);
    for (const p of there) if (p.displayName) people.set(p.id, { id: p.id, name: String(p.displayName), self: false });
    const me = quiet(() => c.localSignalingParticipant?.displayName, null);
    if (me) people.set("self", { id: "self", name: String(me), self: true });
    return there;
  }

  const wallOf = (t) => (t > 1e11 ? t : Date.now() - performance.now() + t);

  function poll() {
    const wall = Date.now(), now = new Map();
    for (const pc of pcs) {
      if (pc.connectionState === "closed") { pcs.delete(pc); continue; }
      for (const r of pc.getReceivers()) {
        if (r.track?.kind !== "audio") continue;
        for (const s of r.getSynchronizationSources())
          if ((s.audioLevel ?? 0) >= LEVEL && wall - wallOf(s.timestamp) < 1000) heard = wall;
        for (const s of r.getContributingSources()) {
          // an entry stays for 10 s after the voice: only one whose time moved on is heard now
          if ((s.audioLevel ?? 1) < LEVEL || seen.get(s.source) === s.timestamp) continue;
          seen.set(s.source, s.timestamp);
          now.set(s.source, wallOf(s.timestamp));
        }
      }
    }
    if (!now.size) return;
    sound = wall;
    const there = participants();
    for (const [csrc, at] of now) {
      const id = ownerOf(csrc, there);
      owner(csrc, id, wall);
      if (id) named = wall;
      const open = spans.findLast((x) => x.csrc === csrc);
      if (open && at - open.end <= HOLD && open.id === id) open.end = Math.max(open.end, at);
      else spans.push({ csrc, id, start: at, end: at });
    }
  }

  function tell(there = []) {
    const now = Date.now();
    spans = spans.filter((x) => now - x.end < KEEP);
    // Teams is open without a call: nothing to say. A call whose object we cannot find is said
    if (!pcs.size || (!call && now - sound > KEEP)) return;
    const receivers = [];
    for (const pc of pcs)
      for (const r of pc.connectionState === "closed" ? [] : pc.getReceivers())
        if (r.track?.kind === "audio")
          receivers.push({ muted: r.track.muted, ssrc: r.getSynchronizationSources().map((s) => [s.source, s.audioLevel ?? null]), csrc: r.getContributingSources().map((s) => [s.source, s.audioLevel ?? null]) });
    const health = { app: "teams", blind: blind(there), heard, named, bad, connections: pcs.size, channels, receivers, dominant, changes, state: quiet(() => call?.state, null) };
    window.postMessage({ femmeMeet: 1, call: `teams-${Math.round(performance.timeOrigin)}-${calls || 1}`, now, people: [...people.values()], sources: [...owners], spans, health }, location.origin);
  }

  function listen(channel) {
    channels[channel.label] ??= 0;
    channel.addEventListener("message", (e) => {
      channels[channel.label]++;
      if (channel.label !== "main-channel" || !(e.data instanceof ArrayBuffer)) return;
      quiet(() => {
        // a few bytes, then JSON: [{"type":"dsh","history":[source, ...]}]
        const t = new TextDecoder().decode(e.data), m = JSON.parse(t.slice(t.indexOf("[")));
        const d = m.find((x) => x.type === "dsh");
        if (d) dominant = [Date.now(), d.history?.[0] ?? null];
      });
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

  /** In the call: connected or on hold, in the frame that has the connection. Not the lobby (10). */
  function onCall() {
    const c = current(), s = c ? quiet(() => c.state, null) : null;
    const live = [...pcs].some((pc) => pc.connectionState === "connected");
    inCall([3, 4, 5].includes(s) && live ? true : [0, 6, 7, 10].includes(s) ? false : null, pcs);
  }
  setInterval(onCall, 1000);
  setInterval(poll, 100);
  // without a voice too: who is there, and that the add-on is heard
  setInterval(() => tell(participants()), 1000);
})();
