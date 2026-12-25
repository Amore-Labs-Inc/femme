// Between the page and the add-on's background: passes what hook.js or teams.js says. The background hands
// over who speaks only while FEMME records; whether a call is on goes as an id and yes or no.
let alive = true;
addEventListener("message", (e) => {
  if (!alive || e.source !== window) return;
  const d = e.data;
  const m = d?.femmeCall === 1 ? { femmeCall: 1, id: d.id, in: d.in, share: d.share } : d?.femmeMeet === 1 ? { ...d, call: d.call ?? location.pathname.slice(1) } : null;
  if (!m) return;
  try {
    chrome.runtime.sendMessage(m).catch(() => {});
  } catch {
    alive = false; // the add-on was updated under this tab: a reload brings it back
  }
});
// the background asks which pages are open before it updates the add-on
chrome.runtime.onMessage.addListener((m, _, answer) => { if (m === "femme?") answer(true); });
