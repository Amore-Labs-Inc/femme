// Whether this page is in a call, and nothing else about it: `{femmeCall: 1, id, in,
// share}`. The id is random, new for every call joined; `share` is whether the user shares the screen in
// it. FEMME asks "Record this meeting?" on it, and not on a shared screen.
(() => {
  const BEAT = 5_000; // ms between two "still in the call"
  const LOST = 10_000; // ms without a connection that are a reconnect, not the end

  /** Whether one of the page's connections sends a screen, a window or a tab. */
  const shares = (pcs) => {
    try {
      return [...pcs].some((pc) => pc.connectionState === "connected" && pc.getSenders().some(({ track: t }) =>
        t?.kind === "video" && t.readyState === "live" && !!t.getSettings().displaySurface));
    } catch { return false; }
  };

  /** Takes, about once a second, whether the call is on: true, false (it is over), or null (it
   *  cannot be told right now), and the page's connections. Gives back whether a call is on. */
  globalThis.__femmeCall = () => {
    let id = null, lost = 0, said = 0, share = false;
    const say = (on) => window.postMessage({ femmeCall: 1, id, in: on, share }, location.origin);
    const over = () => { if (id) say(false); id = null; lost = said = 0; share = false; };
    addEventListener("pagehide", over);
    return (state, pcs) => {
      const now = Date.now(), was = share;
      share = shares(pcs);
      if (state === true) {
        id ??= crypto.randomUUID();
        lost = 0;
        if (now - said >= BEAT || share !== was) said = now, say(true);
      } else if (id) {
        lost ||= now;
        if (state === false || now - lost >= LOST) over();
      }
      return id !== null;
    };
  };
})();
