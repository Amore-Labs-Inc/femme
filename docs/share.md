# Share to FEMME from the iPhone

On the iPhone, Share > FEMME (in the share sheet beside Messages and AirDrop) sends photos, videos,
files, a link or words into a chat on the box. A small sheet shows what is being sent, the managers
and newest chats to pick from, and a line for words. After Send the sheet closes, and iOS finishes
the upload in the background, even with the FEMME app closed. The message reaches the chat as one
written in the app: the words, then one `Attached: <path>` line per file.

A share goes up in pieces of at most 16 MiB, each its own background upload. A broken line costs
one piece, not the whole video, and no piece meets Caddy's 100 MB or 5 minutes for a body (16 MiB
in 5 minutes is about 0.45 Mbit/s), so nothing in Caddy changes for it. Pieces may arrive in any
order and more than once; the box hands the message to the chat once, when the last piece is in.

The app's "Shared" list shows each share as sending, sent or failed, with Retry. A share counts as
sent only when the box has answered that the chat has it ("done"), not when the last piece is up.
The same share is never taken twice: a piece of a share the box already delivered gets "done"
back without a second copy (the box remembers a delivered share's id for 30 days, also over a
restart, so a share the phone resends days later is not delivered again).

## Limits

- At most 16 files, 1 GiB together, in at most 2048 pieces of at most 16 MiB.
- Words up to 32 KiB.
- The box takes no piece when it would have less than 20 GiB of disk free afterwards, counting
  what every open share has announced and not yet sent.
- A phone has at most 4 shares open (begun, not delivered); a fifth takes the place of the oldest
  untouched for an hour (whose pieces are then sent anew if it comes again), else gets 429. Words
  alone take no place. A share to a closed chat leaves nothing.
- The whole box receives 64 MiB at once: a piece costs its Content-Length rounded up to whole MiB
  (at least 1) and gives its place back once it is on the disk. A piece over that gets 429 and is
  sent again later (not counted as a try). The phone hands over at most 32 MB at once, so a share
  of photos goes in one go. Refused pieces are read through, four at a time, so the phone hears
  the answer; above that a refusal is answered at once.
- A piece whose body stops for 2 minutes is dropped (and sent again).
- A share whose pieces stop coming is cleared after 3 days.

## The route (`POST /api/share`)

One request per piece. Only the token stands in the head, so no log of Caddy's can hold the words
or the file names:

```text
POST /api/share
Authorization: Bearer <the device's token>
Content-Length: 4 + <JSON length> + <the piece's length>

<JSON length, u32 big-endian> <JSON> <the piece's bytes>
```

```json
{"v": 2, "id": "<ULID, new for each share>", "sid": "<the chat's id>",
 "text": "words, and the link", "files": [{"name": "IMG_0001.MOV", "size": 123456789}],
 "pieces": 4, "piece": {"k": 0, "file": 0, "at": 0}}
```

Every piece carries the whole description: `pieces` is how many there are in all, `k` this one's
number (0 to `pieces`-1), `file` and `at` where its bytes go in which file. Every file has at least
one piece, and a file's pieces cover it exactly. Words alone are one request with `"pieces": 0`,
no `piece` and no bytes.

The token is the one `/femme/ws` takes; a revoked phone gets 401. The token, the length and the
chat are checked before a piece's bytes are read. Pieces are kept in
`<state>/share-tmp/<device>-<id>/`, written whole under their name or not at all. When the last is
in, the files are put together, moved into `<state>/uploads/<chat>/` under cleaned names (no path
leaves that folder) and handed to the chat; that runs to its end even when the phone's
connection breaks. The chat is checked again before that; one closed meanwhile clears the share.
Once the files are in the chat's folder the pieces go, and the share remembers the files: when the
chat does not take the message (busy, FEMME just restarted), the phone sends any piece again and
the same files are handed over, so no copies pile up. A chat that is gone or closed ends the share
with its files; so does a share that is never finished.

| Answer | Meaning |
|---|---|
| 200 `{"ok":true,"done":false,"have":n,"missing":[..]}` | piece kept; `n` of the share's pieces are in, the first 64 missing named |
| 200 `{"ok":true,"done":true,"dup":false}` | the chat has the message (`dup:true`: it had it before, up to 30 days ago) |
| 400 | a bad piece, one that does not fit the share's first, or pieces that do not make up the files |
| 401 | no token, or this phone is no longer paired |
| 403 | not a chat of this box, closed, a shell, or it takes no messages |
| 411 | no Content-Length |
| 413 | over a limit |
| 429 | the box receives 64 MiB at once already, or the phone has 4 shares open: send again |
| 500 | the box could not write: send again |
| 503 | the chat is busy or the box is stopping: send again |
| 507 | the box's disk is short |

A refusal to a phone with a good token reads the rest of its piece first, so that a proxy in front
passes the refusal on instead of making a 502 of it. The pieces of one share may not come to more
bytes than it announced.

femmed logs a share's id, its piece numbers and sizes, never the token, the words or a file name.
The route reads nothing out: no chat list, no transcript.
