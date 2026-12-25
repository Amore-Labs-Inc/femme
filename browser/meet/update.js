// Keeps the add-on up to date, when it was loaded from the folder that only a FEMME release writes
// (laptop/addon-install.sh). `released.json` there names the version and the checksum of every file. A higher
// version whose files are all there is taken over by a reload; never while a Meet or Teams page is open,
// which would lose the add-on until that page is loaded again. Loaded from anywhere else there is no list,
// and nothing is taken over.
const LOOK = 5; // minutes

const onDisk = async (file) => {
  const r = await fetch(chrome.runtime.getURL(file), { cache: "no-store" });
  if (!r.ok) throw Error(file);
  return r.arrayBuffer();
};
const json = async (file) => JSON.parse(new TextDecoder().decode(await onDisk(file)));
const sum = async (file) =>
  [...new Uint8Array(await crypto.subtle.digest("SHA-256", await onDisk(file)))].map((b) => b.toString(16).padStart(2, "0")).join("");

/** Whether version `a` is above `b`, number by number: 0.10.0 is above 0.9.0. */
const higher = (a, b) => {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number));
  for (let i = 0; i < 4; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return false;
};
/** Whether every file is there as it was released. */
const complete = async ({ version, files }) => {
  if (!files["manifest.json"] || (await json("manifest.json")).version !== version) return false;
  for (const [file, want] of Object.entries(files)) if (await sum(file) !== want) return false;
  return true;
};
/** Whether a page the add-on works in is open: it asks every tab, and only such a page answers. */
const inUse = async () => {
  const asked = (await chrome.tabs.query({})).map((t) => chrome.tabs.sendMessage(t.id, "femme?").catch(() => false));
  return (await Promise.all(asked)).some((a) => a === true);
};
const update = async () => {
  const there = await json("released.json");
  if (!higher(there.version, chrome.runtime.getManifest().version)) return;
  if (await complete(there) && !await inUse()) chrome.runtime.reload();
};
const look = () => void update().catch(() => {}); // no list, or a file is missing
// this file runs anew whenever the add-on is woken: an alarm that is set keeps its time
chrome.alarms.get("update").then((set) => set || chrome.alarms.create("update", { delayInMinutes: LOOK, periodInMinutes: LOOK }));
chrome.alarms.onAlarm.addListener(look);
chrome.runtime.onStartup.addListener(look);
