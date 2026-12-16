# State: decisions, rejected options, open questions

The owner's decisions, newest last. Each says what was rejected and why. `awaiting-human` marks
something only the owner can answer; nothing is built on a guess until they do.

| # | Date | Decision | Rejected, and why |
|---|---|---|---|
| D1 | 2026-12-12 | The model router suggests a model for the message being written; the user picks. | Routing automatically: a wrong pick costs a whole turn and the user cannot see why. Auto came later as a per-chat switch (`docs/router.md`). |
| D2 | 2026-12-12 | Desktop and phone report app-only feature use through the existing board request, `POST /api/usage`. | A new request variant: any daemon older than the app drops the connection on a variant it does not know, so an app update would cut users off. |
| D3 | 2026-12-12 | The eye-care heart shows at every dry moment and stays until the next blink. Rest and slow-blink invitations are coloured cards with confirm and decline. | A heart that fades on a timer: it says the eyes are fine when they are not. An invitation with no way to decline: the user did not know what it wanted. |
| D4 | 2026-12-13 | With nobody in view for 2 minutes the camera goes off; a key press, pointer move or window activation brings it back. | Leaving the camera on: a camera filming an empty chair is the kind of thing that makes a user turn the feature off for good. |
| D5 | 2026-12-13 | Eyes kept shut are resting, not blinking, for as long as they are shut: no heart, and the time counts as away from the screen. The openness level is learnt from open eyes only. | Letting the level follow whatever the camera reads: after 3 s shut eyes became "open", and a 30 s rest read as 140 blinks (`docs/evidence/eyes-kept-shut.md`). |
| D6 | 2026-12-13 | Paxel was run with YC's own uploader on the femme project, from the laptop. | The server: Paxel answers HTTP 451 there (region). |

## Open

| What | State |
|---|---|
| Eye care on the owner's laptop (real webcam, real screen tint) | `awaiting-human`: needs their yes; only recorded clips so far. |
| Which kind of app the in-FEMME preview handles first (web, phone, desktop) | `awaiting-human` |
| Whether the yes/no decision model scores router suggestions or gates web searches | `awaiting-human` |
| Local models switch: where the engine and the Inkling 2 Mini weights sit on the laptop, which offload flags its 4050 needs, and the context window pi should be told | `awaiting-human` for the llama.cpp path only (on the laptop the switch runs Strata's own install of the model, `.local/share/strata/install/strata-inkling-2-mini-sq-10.json`, which works): otherwise the switch reads `~/inkling` (`FEMME_LOCAL_MODELS_DIR`), `llama-server` + `inkling-2-mini-sq-10.gguf`, `FEMME_INKLING_CTX` / `FEMME_INKLING_ARGS`; the defaults are guesses until the owner says. The patched provider sets no `contextWindow`, so pi does not compact before the server (`-c`) refuses; a window and a `reserveTokens` under it (default 16384) must be chosen together. |
| A gaze that settles very low for good reads as shut until the camera restarts | Known limit of D5; no fix chosen. |
