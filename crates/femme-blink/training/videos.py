"""Lists the talking-head videos the eye network learns from: Wikitongues' recordings on Wikimedia
Commons that carry a licence with no share-alike term (CC0, public domain, CC BY 3.0, CC BY 4.0).

usage: videos.py <out.json> [how many titles to look at, default 900]

Each entry: title, duration, licence, author, and the URL of the transcode nearest 480 rows.
"""
import json
import random
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

OUT = sys.argv[1]
LOOK_AT = int(sys.argv[2]) if len(sys.argv) > 2 else 900
AGENT = "blink-model-research/0.1 (automated; research)"
OPEN = {"CC0", "Public domain", "CC BY 3.0", "CC BY 4.0"}
# Shorter has too few blinks; longer is a lecture, not a face.
SECONDS = (45, 1500)


def api(**query):
    query.update(format="json", formatversion="2")
    url = "https://commons.wikimedia.org/w/api.php?" + urllib.parse.urlencode(query)
    request = urllib.request.Request(url, headers={"User-Agent": AGENT})
    for attempt in range(8):
        try:
            answer = json.load(urllib.request.urlopen(request, timeout=40))
        except urllib.error.HTTPError as e:
            if e.code != 429 and e.code < 500:
                raise
            wait = int(e.headers.get("Retry-After") or 0) or 5 * (attempt + 1)
            print("  http", e.code, "waiting", wait, flush=True)
            time.sleep(min(wait, 120))
            continue
        if "query" in answer:
            return answer
        print("  api said", str(answer.get("error", answer))[:120], "- waiting", flush=True)
        time.sleep(20 * (attempt + 1))
    raise SystemExit("gave up")


titles, more = [], {}
while len(titles) < LOOK_AT:
    found = api(action="query", list="search", srsearch="Wikitongues filetype:video", srnamespace="6", srlimit="50", **more)
    titles += [hit["title"] for hit in found["query"]["search"]]
    if "continue" not in found:
        break
    more = {"sroffset": str(found["continue"]["sroffset"])}
    time.sleep(3.0)
print(len(titles), "titles", flush=True)

videos = []
for i in range(0, len(titles), 25):
    pages = api(action="query", titles="|".join(titles[i:i + 25]), prop="videoinfo", viprop="url|size|derivatives|extmetadata|mime")
    for page in pages["query"]["pages"]:
        info = (page.get("videoinfo") or [{}])[0]
        meta = info.get("extmetadata", {})
        small = [d for d in info.get("derivatives", [])
                 if d.get("type", "").startswith("video/") and 300 <= int(d.get("height") or 0) <= 500]
        if not small or not info.get("duration"):
            continue
        nearest = min(small, key=lambda d: abs(int(d["height"]) - 480))
        videos.append({
            "title": page["title"],
            "duration": info["duration"],
            "license": meta.get("LicenseShortName", {}).get("value", ""),
            "artist": meta.get("Artist", {}).get("value", "")[:120],
            "src": nearest["src"],
        })
    time.sleep(3.0)

usable = [v for v in videos if v["license"] in OPEN and SECONDS[0] <= float(v["duration"]) <= SECONDS[1]]
random.Random(3).shuffle(usable)
json.dump(usable, open(OUT, "w"), indent=1)
print(f"{len(videos)} videos with a small transcode, {len(usable)} of them usable (open licence, {SECONDS[0]} to {SECONDS[1]} s)")
