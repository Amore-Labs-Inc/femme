// Asks FEMME on this computer whether it records; only then hands over who speaks. No other address.
const FEMME = "http://127.0.0.1:8178/meet";
chrome.runtime.onMessage.addListener((m) => {
  (async () => {
    const r = await fetch(FEMME);
    if (!r.ok || !(await r.json()).recording) return;
    await fetch(FEMME, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(m) });
  })().catch(() => {}); // FEMME is not running
});
