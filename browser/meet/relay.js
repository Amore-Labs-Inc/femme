// Between the page and the add-on's background: passes what hook.js or teams.js says, only while FEMME records.
let alive = true;
addEventListener("message", (e) => {
  if (!alive || e.source !== window || e.data?.femmeMeet !== 1) return;
  try {
    chrome.runtime.sendMessage({ ...e.data, call: e.data.call ?? location.pathname.slice(1) }).catch(() => {});
  } catch {
    alive = false; // the add-on was updated under this tab: a reload brings it back
  }
});
