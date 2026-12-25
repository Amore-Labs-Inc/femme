// Whether this page is in a call, and nothing else about it: `{femmeCall: 1, id, in}`.
// The id is random, new for every call joined. FEMME asks "Record this meeting?" on it.
(() => {
  const BEAT = 5_000; // ms between two "still in the call"
  const LOST = 10_000; // ms without a connection that are a reconnect, not the end

  /** Takes, about once a second, whether the call is on: true, false (it is over), or null (it
   *  cannot be told right now). Gives back whether a call is on. */
  globalThis.__femmeCall = () => {
    let id = null, lost = 0, said = 0;
    const say = (on) => window.postMessage({ femmeCall: 1, id, in: on }, location.origin);
    const over = () => { if (id) say(false); id = null; lost = said = 0; };
    addEventListener("pagehide", over);
    return (state) => {
      const now = Date.now();
      if (state === true) {
        id ??= crypto.randomUUID();
        lost = 0;
        if (now - said >= BEAT) said = now, say(true);
      } else if (id) {
        lost ||= now;
        if (state === false || now - lost >= LOST) over();
      }
      return id !== null;
    };
  };
})();
