// Runs inside the Teams page, before Teams' own code, and does for Teams what hook.js does for Meet:
// it only listens. The others arrive as one mix; each packet names the sources that are in it (its
// CSRC), and Teams' own call object knows which participant has which source. It reads both, changes
// nothing in the call, and once a second hands the last minute to relay.js, in hook.js' format.
// Teams also says itself who is loudest ("dsh"): seconds late, one person at a time. That is told
// apart from the voices, as `loud`, and names nobody: how late it is has to be seen in a real call first.
(() => {
  const OUTER = Symbol.for("femme.teams");
  // a blank frame inside Teams' page is not a page of its own: its connections are the page's
  if (location.href?.startsWith("about:")) {
    delete globalThis.__femmeCall;
    try {
      const outer = window.parent !== window && window.parent[OUTER];
      if (outer) Object.defineProperty(window, OUTER, { value: outer, configurable: true }), outer(window);
    } catch { /* another site's frame */ }
    return;
  }
  const LEVEL = 0.01; // quieter than this is not speech; Teams often gives no level at all
  const LOUD = LEVEL * LEVEL / 5; // energy in a second that is speech: a fifth of it at that level
  const HOLD = 400; // ms without sound that end a span
  const LATE = 10_000; // ms a name may come after the voice
  const KEEP = 60_000; // spans are repeated, and can still be corrected, this long
  const LOBBY = 7; // participant.state: waits to be let in

  const inCall = globalThis.__femmeCall();
  delete globalThis.__femmeCall;
  const pcs = new Set(), people = new Map(), owners = new Map(), seen = new Map(), channels = {};
  let spans = [], sound = 0, heard = 0, named = 0, bad = 0, call = null, calls = 0;
  const changes = []; // [when, source, from, to]: how late Teams says that a number is another's now
  let noises = []; // [from, to] of the call's own sound
  let loud = []; // [when, source, person or null]: each time Teams says that another is loudest
  const unsure = new WeakSet(); // of `loud`: the number was changing hands, no name comes later
  const energy = new WeakMap(); // receiver -> all the sound it has played
  const settled = new WeakSet(); // of `loud`: those counted in `whose`
  const kinds = {}; // the other messages of that channel, by first sign and length: never what they say
  const whose = {}; // how often a loudest number found its person, and why not when it did not
  const tellers = new Set(); // connections that said who is loudest
  const packets = new WeakMap(); // receiver -> how much it got: one that gets nothing is not the sound's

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

  /** Why source `n` is nobody's. */
  function unfound(n, there) {
    if (!there.length) return "nobody there";
    if (there.filter((p) => has(p, n)).length > 1) return "two with it";
    const lists = there.flatMap((p) => quiet(() => items(p.endpoints?.endpointDetails).flatMap((d) => items(d?.mediaStreams)), []));
    if (lists.some((m) => Number(m?.sourceId) === n)) return "another kind of stream";
    return lists.length ? "no stream with it" : "no media list";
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
    // the same for the loudest: since when the number is the new one's is not known for the last minute
    if (!was || !loud.some((x) => x[1] === csrc)) return;
    const from = now - KEEP, i = loud.findLastIndex((x) => x[0] < from);
    if (loud[i]?.[1] === csrc) loud.splice(i + 1, 0, [from, csrc, null]);
    for (const x of loud) if (x[1] === csrc && x[0] >= from) x[2] = null, unsure.add(x);
  }

  /** Whose loudest number `n` is. With two calls that both tell theirs (one on hold) nobody's: their
   *  numbers may be the same. */
  const loudestOwner = (n, there) => (two() ? null : ownerOf(n, there));
  const two = () => [...tellers].filter((pc) => pc.connectionState === "connected").length > 1;

  /** The loudest number stays the same when its person leaves and when it is given to another. */
  function follow(there, now) {
    const x = loud.at(-1);
    if (!x || x[1] === null) return;
    const id = loudestOwner(x[1], there);
    owner(x[1], id, now);
    const last = loud.at(-1);
    if ((last[2] || unsure.has(last) || settled.has(last)) && last[2] !== id) loud.push([now, x[1], id]);
  }

  function participants() {
    const c = current();
    if (c !== call && c) {
      // another call: its sources are numbered anew
      if (call) tell(), spans = [], people.clear(), owners.clear(), seen.clear(), loud = [];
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

  /** From when to when the call itself had sound, whoever it was: `loud` is measured against it. */
  function noise(at) {
    const last = noises.at(-1);
    if (last && at - last[1] <= HOLD) last[1] = at;
    else noises.push([at, at]);
  }

  function poll() {
    const wall = Date.now(), now = new Map();
    for (const pc of pcs) {
      if (pc.connectionState === "closed") { pcs.delete(pc); continue; }
      for (const r of pc.getReceivers()) {
        if (r.track?.kind !== "audio") continue;
        for (const s of r.getSynchronizationSources())
          if ((s.audioLevel ?? 0) >= LEVEL && wall - wallOf(s.timestamp) < 1000) heard = wall, noise(wall);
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
    noises = noises.filter((x) => now - x[1] < KEEP);
    // the last minute, and the one that was loudest when it began
    loud = loud.filter((x, i) => i === loud.length - 1 || now - loud[i + 1][0] < KEEP);
    follow(there, now);
    for (const x of loud) {
      if (x[1] === null || settled.has(x) || unsure.has(x)) continue;
      x[2] ??= loudestOwner(x[1], there);
      if (!x[2] && now - x[0] < LATE) continue;
      settled.add(x);
      const why = x[2] ? "found" : two() ? "two calls" : unfound(x[1], there);
      whose[why] = (whose[why] ?? 0) + 1;
    }
    spans = spans.filter((x) => now - x.end < KEEP);
    // Teams is open without a call: nothing to say. A call whose object we cannot find is said
    if (!pcs.size || (!call && now - sound > KEEP)) return;
    const receivers = [];
    for (const pc of pcs)
      for (const r of pc.connectionState === "closed" ? [] : pc.getReceivers())
        if (r.track?.kind === "audio")
          receivers.push({ muted: r.track.muted, packets: packets.get(r) ?? null, ssrc: r.getSynchronizationSources().map((s) => [s.source, s.audioLevel ?? null]), csrc: r.getContributingSources().map((s) => [s.source, s.audioLevel ?? null]) });
    const health = { app: "teams", blind: blind(there), heard, named, bad, connections: pcs.size, channels, kinds, whose, receivers, streams: streams(there), changes, state: quiet(() => call?.state, null) };
    window.postMessage({ femmeMeet: 1, call: `teams-${Math.round(performance.timeOrigin)}-${calls || 1}`, now, people: [...people.values()], sources: [...owners], spans, loud, sound: noises, health }, location.origin);
  }

  /** Which audio numbers Teams' call object gives to whom, as it stands there. */
  const streams = (there) => there.flatMap((p) => quiet(() => items(p.endpoints?.endpointDetails).flatMap((d) =>
    items(d?.mediaStreams).filter((m) => m?.type === "audio").map((m) => [Number(m.sourceId), p.id])), []));

  /** The numbers of a "who is loudest" message, the loudest first; null for any other message. Only
   *  such a message is parsed: the rest can hold what people say. */
  function loudest(data) {
    const t = new TextDecoder().decode(data), at = t.indexOf('"dsh"');
    // a few bytes, then JSON: [{"type":"dsh","history":[source, ...]}]
    for (let i = t.indexOf("["); i >= 0 && i < at; i = t.indexOf("[", i + 1)) {
      try { return JSON.parse(t.slice(i)).find((x) => x.type === "dsh").history ?? []; } catch { /* one of the few bytes */ }
    }
    const first = /[[{]/.exec(t.slice(0, 16))?.[0] ?? "-", n = data.byteLength;
    const kind = (at < 0 ? "" : "dsh ") + first + (n < 64 ? " short" : n < 512 ? " middle" : " long");
    kinds[kind] = (kinds[kind] ?? 0) + 1;
    return null;
  }

  const listened = new WeakSet();
  function listen(channel, pc) {
    if (listened.has(channel)) return;
    listened.add(channel);
    channels[channel.label] ??= 0;
    channel.addEventListener("message", (e) => {
      channels[channel.label]++;
      // (not instanceof: a blank frame has an ArrayBuffer of its own)
      if (channel.label !== "main-channel" || Object.prototype.toString.call(e.data) !== "[object ArrayBuffer]") return;
      quiet(() => {
        const history = loudest(e.data);
        if (!history) return;
        tellers.add(pc);
        const there = participants(), n = history[0] ?? null;
        if (loud.length && loud.at(-1)[1] === n) return;
        const id = n === null ? null : loudestOwner(n, there);
        loud.push([Date.now(), n, id]);
        owner(n, id, Date.now());
      });
    });
  }

  function watch(pc) {
    if (pcs.has(pc) || pc.connectionState === "closed") return;
    pcs.add(pc);
    pc.addEventListener("datachannel", (e) => listen(e.channel, pc));
    pc.addEventListener("connectionstatechange", () => { if (pc.connectionState === "closed") pcs.delete(pc), tellers.delete(pc); });
  }

  /** Sees every connection made in `w`, by whichever name or way it is made. */
  function hear(w) {
    const Native = w.RTCPeerConnection;
    if (!Native) return;
    const Seen = new Proxy(Native, {
      construct(target, args, self) {
        const pc = Reflect.construct(target, args, self);
        watch(pc);
        return pc;
      },
    });
    for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) if (w[name]) w[name] = Seen;
    for (const name of ["createDataChannel", "setLocalDescription", "setRemoteDescription"]) {
      const own = Native.prototype[name];
      if (own) Native.prototype[name] = function (...a) {
        const made = own.apply(this, a);
        quiet(() => { watch(this); if (name === "createDataChannel") listen(made, this); });
        return made;
      };
    }
  }
  hear(window);
  Object.defineProperty(window, OUTER, { value: hear, configurable: true });

  /** How much each receiver got, and whether what it played was loud: the call's own sound, also where
   *  no source gives a level. */
  function count() {
    for (const pc of pcs)
      for (const r of pc.connectionState === "closed" ? [] : pc.getReceivers())
        if (r.track?.kind === "audio") r.getStats?.().then((all) => all.forEach((x) => {
          if (x.type !== "inbound-rtp") return;
          packets.set(r, x.packetsReceived ?? null);
          const was = energy.get(r), is = x.totalAudioEnergy;
          if (typeof is !== "number") return;
          energy.set(r, is);
          if (was !== undefined && is - was > LOUD) heard = Date.now();
        }), () => {});
  }

  /** In the call: connected or on hold, in the frame that has the connection. Not the lobby (10). */
  function onCall() {
    const c = current(), s = c ? quiet(() => c.state, null) : null;
    const live = [...pcs].some((pc) => pc.connectionState === "connected");
    inCall([3, 4, 5].includes(s) && live ? true : [0, 6, 7, 10].includes(s) ? false : null, pcs);
  }
  setInterval(onCall, 1000);
  setInterval(poll, 100);
  setInterval(count, 1000);
  // without a voice too: who is there, and that the add-on is heard
  setInterval(() => tell(participants()), 1000);
})();
