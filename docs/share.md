# Share to FEMME from the iPhone

On the iPhone, Share > FEMME (in the share sheet beside Messages and AirDrop) sends photos, videos,
files, a link or words into a chat on the box. A small sheet shows what is being sent, the managers
and newest chats to pick from, and a line for words. After Send the sheet closes, and iOS finishes
the upload in the background, even with the FEMME app closed. The message reaches the chat as one
written in the app: the words, then one `Attached: <path>` line per file.

The app's "Shared" list shows each share as sending, sent or failed, with Retry. A share counts as
sent only when the box has said so. The same share is never taken twice: a retry of a share the
box already has gets "sent" back without a second copy (the box remembers it for 24 hours, also
over a restart).

## Limits

- At most 16 files, 560 MiB together (Caddy lets 600 MB through for this route alone).
- Words up to 32 KiB.
- The box takes nothing when it would have less than 20 GiB of disk free afterwards.
- Two shares at a time on the box; a third waits for the phone's retry.
- A body that stops for 2 minutes is dropped. Caddy in front allows 5 minutes for a whole body
  (`read_body`), so a 560 MiB video needs about 16 Mbit/s of upload until that limit changes.

## The route (`POST /api/share`)

The phone's share extension sends:

```text
POST /api/share
Authorization: Bearer <the device's token>
X-Femme-Share: <base64url, no padding, of the JSON below>
Content-Length: <the files' sizes added up>

<the files' bytes, one after another, in the order of "files">
```

```json
{"v": 1, "id": "<ULID, new for each share>", "sid": "<the chat's id>",
 "text": "words, and the link", "files": [{"name": "IMG_0001.jpg", "size": 123456}]}
```

The token is the one `/femme/ws` takes; a revoked phone gets 401. Everything is checked from the
head before the body is read. Files are written in pieces to `<state>/share-tmp/<id>/` and then
moved into `<state>/uploads/<chat>/` under cleaned names (no path leaves that folder); a broken-off
upload leaves nothing, and what a crash left is removed at the next start. Once the body is in,
the delivery runs to its end even when the phone's connection breaks; a retry then gets 409 while
it runs and `dup:true` after. When the chat takes nothing (closed, busy), the files go again.

| Answer | Meaning |
|---|---|
| 200 `{"ok":true,"id":..,"dup":false}` | delivered (`dup:true`: it was delivered before) |
| 400 | the description is wrong, the sizes do not add up, or the id belongs to another share |
| 401 | no token, or this phone is no longer paired |
| 403 | not a chat of this box, closed, a shell, or it takes no messages |
| 409 | this share is being received right now |
| 413 | over a limit |
| 429 | two shares are being received already |
| 500 | the box could not write the files: try again |
| 503 | the chat is busy or the box is stopping: try again |
| 507 | the box's disk is short |

femmed logs a share's id, its file count and bytes, never the token, the words or a file name.
Caddy drops the `X-Femme-Share` header from its own logs (`log` filter in the global block).
The route reads nothing out: no chat list, no transcript.
