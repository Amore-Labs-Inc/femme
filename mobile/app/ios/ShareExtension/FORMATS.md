# Share to FEMME: what the app, the extension and the box hand each other

Three writers meet here: the share extension (Swift, `ios/ShareExtension/`), the app's native
part (Swift, `ios/Runner/ShareOut.swift`: the background upload session and the `femme/share`
channel) and the app's Dart (`lib/state/share_in.dart`). Every file has exactly one writer, is
written whole to `<name>.tmp` and renamed into place, and carries `"v"`; a reader skips a file
whose `v` it does not know and ignores keys it does not know. No line in any log, on either side,
holds a chat name, a title, the words, a file name, a share's id or a chat's id: only a piece's
number and the box's answer code.

The box's side is `POST /api/share` (`docs/share.md` in the repo root).

## Where

App Group `group.org.exposureai.femme` (both App IDs carry it). Dart cannot find its folder, so the
channel gives it (below). Everything lives under `<group>/share/`, made by the native side with
file protection `completeUntilFirstUserAuthentication` and marked excluded from backups.

```text
share/targets.json          written by Dart     whom the sheet offers
share/out/<id>/status.json  written by Swift    one share's state (extension, then the app's native part)
share/out/<id>/p-<k>        written by Swift    piece k's request body, until the box has it
share/out/.stage-<ulid>/    written by Swift    the sheet's copies while it is open; skip it
```

`<id>` is the share's ULID (26 characters), also its idempotency id at the box.

## targets.json (Dart writes, the extension reads)

```json
{"v": 1, "at": 1767182400, "base": "https://femme.exposureai.org",
 "targets": [{"sid": "01J...", "name": "Desk", "kind": "manager"},
             {"sid": "01J...", "name": "Fix the login page", "kind": "chat"},
             {"sid": "01J...", "name": "Old price list", "kind": "chat", "more": true}]}
```

Managers first, then the newest chats (at most 12 of those), then every other open chat with
`more`: archived, or older than the 12. Ids and names only: no message text,
no token. Written after every sync that changes the list; deleted on unpair / box removed (the
channel's `reset` does that too). Without this file the sheet says "Open FEMME once to set up
sharing" and offers only Cancel.

## last-target (the sheet writes, nobody else reads)

The sid the sheet last sent to, plain text, written whole; the sheet ticks it next time (none the
first time: Send stays grey until a chat is chosen). `reset` removes it with `targets.json`.

The sheet lists every manager first, then the other targets in `targets.json`'s order (newest
first), with a search line above when there are more than ten or any with `more`. Those are left
out of the list until words are searched for; only the ticked one always shows.

## out/<id>/status.json (Swift writes, Dart reads)

```json
{"v": 1, "id": "01J...", "created": 1767182400, "updated": 1767182460,
 "sid": "01J...", "target": "Desk", "base": "https://femme.exposureai.org",
 "files": 3, "bytes": 52428800, "pieces": 5, "have": 2,
 "state": "sending", "error": null}
```

- `state`: `sending` (pieces going up or waiting for iOS), `sent` (the box answered `done:true`,
  so the chat has the message), `failed` (`error` says why, Retry may help), `refused` (`error`
  says why, Retry will not help: the chat is gone or closed, the phone is no longer paired, too
  big).
- `have`: pieces the box has, from its last answer. `tries`, `waits`, `acked`, `held` and `narrow`, when
  present, are the native side's own bookkeeping (tries and 429s per piece, pieces the box has,
  pieces given up in this round); Dart ignores them.
- Never `sent` before the box says `done`. The extension writes status.json ONCE, as `sending`,
  after all pieces are cut and before the first upload starts, and never again; the app's native
  part writes every later state, also while FEMME is closed: iOS wakes the app in the background when
  the extension's uploads end (`handleEventsForBackgroundURLSession`), and it reads the box's
  answers there, without Flutter.
- `error` is one of: `not paired` (401, or the phone was paired with another box since), `chat
  closed` (403), `too big` (413), `box disk full` (507), `box too old` (404, or 415 from an older
  box), `no connection`, `box busy` (429 thirty times; a 429 is not a try, a cut-off piece is: 0, 408, 502), `not sent`, `expired` (not sent within 14
  days of `created`: its pieces are gone, state `refused`; the row says "too old, share it
  again").
- While pieces are still in flight a share stays `sending`, also when one of them failed; when
  none is in flight and nothing is left to send without `done`, it becomes `failed` with the last
  reason heard. A `done` that comes after that still makes it `sent`.
- A share folder without status.json is a sheet that ended while cutting pieces: skip it; the
  native side removes it after an hour.
- At every start of the app, and each time it comes to the front, the native side looks at each
  `sending` share: what the box does not have and iOS does not carry goes again (at most 34 MiB of a
  share in flight at once, each piece counted as the box counts it, whole MiB rounded up and at
  least 1, under the 64 the whole box takes; a piece sent again goes through the same window:
  a share of photos goes in one go, a big video 32 MB at a time; after a piece was cut off, one
  piece at a time until Retry or `sent`), else the share becomes `failed`. A share the sheet saw arrive
  (its process heard the box's last answer and may not write) goes once more and comes back
  `done` (`dup`). `sending` and `failed` shares older than 14 days from `created` are `expired`. While the sheet's
  process still holds a share's background session (iOS lets one process at a time), the app's
  session for it ends with -996: that is no answer and no try; the share stays `sending` and the
  app looks again 10 s later, then every 30 s while it is in front. The sheet's process
  lets go of the session as soon as it has nothing left to do. Whatever the cause, while FEMME is
  in front and any share is `sending`, the app looks at the shares every 30 s.
- `out/<id>/done` (empty, written whole): the sheet's process heard the box say `done`. Its one
  writer is the sheet; the app finds it at its next look and marks the share `sent` without a
  POST.

## Who deletes

- Piece files stay until the box answers `done` (an open share the box dropped, after 3 days or
  an idle hour, needs them all again; its answers' `missing` says which).
- When the share is `sent`, nothing but `status.json` is left; the native side deletes the whole
  `out/<id>/` 7 days after `sent`, or when Dart calls `forget`.
- `failed` keeps its piece files for Retry until 14 days after `created`; then they go and the share
  becomes `refused` / `expired`. `refused` deletes them at once; its status goes 7 days later.
- `reset` (unpair, box removed) cancels every transfer first, then deletes `targets.json`, all of
  `out/` and the shared token copy.

## Retry

The channel's `retry(id)` sends again, through the same background session and the same route,
every piece the box does not have yet, under the same id. The box remembers a delivered id for 30
days, and the phone sends a share only within 14 days of `created`: a share that did arrive answers
`done` (`dup`) and is never delivered twice. A 429 (the box busy) is not a try: the piece waits
30 s, then twice as long each time, up to 15 minutes. Not through BlobPut + Prompt: a
share may be up to 1 GiB, and a BlobPut is at most 64 MiB, held in memory several times over; and
the box would not know the two were one share.

## The channel `femme/share` (Runner, Swift; Dart calls it)

| Method | Arguments | Answer |
|---|---|---|
| `folder` | none | the path of `<group>/share/` (made if missing), or `null` without the App Group |
| `retry` | `{"id": "<ULID>"}` | `true` when pieces were queued again, `false` when there is nothing left to send or the share is past its 14 days (then `expired`) |
| `forget` | `{"id": "<ULID>"}` | `null`; the share's folder is gone (a share still `sending` is cancelled first) |
| `reset` | none | `null`; targets, outbox and the shared token copy are gone |

Dart reads `out/*/status.json` itself: when the app comes to the front, and every 2 s while the
Shared list is on screen.

## The token

The app keeps its device token with flutter_secure_storage 11.2.0 (darwin 0.4.3), and nothing in
Dart changes for sharing:

- `kSecClass` = `kSecClassGenericPassword`
- `kSecAttrService` = `flutter_secure_storage_service` (the plugin's default `accountName`)
- `kSecAttrAccount` = `femme.token`
- `kSecAttrAccessGroup`: none given, so the app's default group,
  `RYTWUZ23JG.org.exposureai.femmeMobile`
- `kSecAttrAccessible` = `kSecAttrAccessibleAfterFirstUnlock` (`first_unlock`)

The extension reads that item with the access group named explicitly; its entitlements carry
`$(AppIdentifierPrefix)org.exposureai.femmeMobile` in `keychain-access-groups`. If a device test
shows it cannot (Apple's rules for an extension reading the app's default group), the native part
copies the token into `RYTWUZ23JG.org.exposureai.femme.shared` (service `femme.share`, account
`token`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`) when the app starts paired, and
`reset` deletes that copy. Either way the old item stays exactly as it is, and Dart only has to
call `reset` on unpair / box removed.

`Runner.entitlements` lists `$(AppIdentifierPrefix)org.exposureai.femmeMobile` FIRST in
`keychain-access-groups`: an item written without a group goes into the first one, so the token
stays where 0.8.0 put it. To check on the phone: 0.9.1 installed over 0.8.0 is still paired.
