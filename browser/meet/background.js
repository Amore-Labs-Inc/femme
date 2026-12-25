// Talks to FEMME on this computer, and to no other address.
// - Who speaks: asks FEMME whether it records, and only then hands it over.
// - Whether a call is on: a random id, yes or no, and whether the screen is shared; nothing else.
const FEMME = "http://127.0.0.1:8178";
const post = (path, body) =>
  fetch(FEMME + path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
chrome.runtime.onMessage.addListener((m) => {
  (async () => {
    if (m.femmeCall === 1) return void (await post("/call", { id: String(m.id), in: m.in === true, share: m.share === true }));
    const r = await fetch(FEMME + "/meet");
    if (!r.ok || !(await r.json()).recording) return;
    await post("/meet", m);
  })().catch(() => {}); // FEMME is not running
});
importScripts("update.js");
