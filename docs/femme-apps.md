# FEMME apps with their own screen: the feed

A FEMME app with its own screen (the town game is the first) is given one thing to draw from:
the feed. It is every app the registry knows (docs/apps.md) and what happened to them lately,
read-only, with nothing secret in it: no variable, no name of one, no note.

This page is the contract for whoever builds such an app. Fields are only ever added; `v` is
raised only if a field ever changed its meaning, which is not planned.

## Asking

`GET /api/apps/feed` over `Req::BoardApi`, like every apps route.

- `?since=<rev>`: only the events after that number (the `rev` of the last answer). The apps
  are always all there: they are the state, the events are what changed.
- `?wait=<seconds>` (25 at most): when there is no event after `since`, the answer is held
  until one comes or the time is up. A screen that asks again as soon as it is answered learns
  of a change within a second and costs nothing while nothing happens.
- A first reader (`since` 0 or absent) gets the newest 200 events.

The daemon looks at the machines every two minutes, so a state is at most that old.

## The answer

```json
{ "v": 1, "rev": 1842, "now": "2026-12-17T09:00:00+00:00",
  "apps": [
    { "id": "exposure-ai", "title": "Exposure: site, academy, members, API",
      "org": "Exposure", "group": "", "kind": "web",
      "source": "dokploy", "where": "darkosxl",
      "status": "up", "since": "2026-12-16T15:44:29+00:00", "in_use": true,
      "domains": ["exposureai.org", "academy.exposureai.org"],
      "usage": { "requests_30d": 4210, "mb_in_30d": 998, "last_seen": "2026-12-17" },
      "deploy": { "last": "2026-12-16T15:42:32.000Z", "state": "done", "count_30d": 11 },
      "size": { "mem_mb": 280, "env_vars": 76 },
      "admin_cli": false, "has_screen": false } ],
  "events": [
    { "rev": 1841, "ts": "2026-12-16T15:44:40+00:00", "app": "exposure-ai",
      "kind": "deployed", "detail": "" } ] }
```

An app:

| Field | What it is |
| --- | --- |
| `id` | Its name in FEMME; stable. Events name apps by it. |
| `title`, `org`, `group`, `kind` | From its manifest; any may be empty. `group` ties apps that are one thing (`mail`). |
| `source` | `dokploy`, `docker`, `systemd`, `aws-ec2`, `femme`. |
| `where` | The host's name, or `aws:<region>` for a machine. |
| `status` | `up`, `down`, `stopped`, `error`, `deploying`, `scheduled` (a timer starts it), `unreachable`; empty for a FEMME app (`source` `femme`), which runs on no machine. |
| `since` | When it last changed state or was deployed, as far as the events kept go back; else null. |
| `in_use` | Whether anything used it in the last 30 days. |
| `domains` | Its sites, the main one first. |
| `usage.requests_30d` | Web requests over 30 days (counted from the day the logs were switched on, 2026-12-17). |
| `usage.mb_in_30d` | Megabytes received over 30 days. |
| `usage.last_seen` | The last day it received anything, or null. |
| `deploy.last`, `deploy.state` | Its last deploy and how it ended (`done`, `error`, `running`); null outside Dokploy. |
| `deploy.count_30d` | Deploys seen in the last 30 days. |
| `size.mem_mb`, `size.env_vars` | Memory in use now (null when unknown) and how many variables it has. |
| `admin_cli` | Whether it has an admin CLI. |
| `has_screen` | Whether it is itself a FEMME app with a screen. |

An event: `rev` (its number, rising by one), `ts`, `app`, `kind`, `detail`. Kinds: `created`,
`removed`, `up`, `down`, `stopped`, `error`, `deploying`, `deployed`, `deploy_failed`,
`domain_changed`, `action` (detail: `restart by desk`), `deleted`, and the ones about an app's
variables (`env_changed`, `env_imported`, `env_drift`, `env_conflict`, `secret_revealed`), whose
`detail` is always empty here. An unknown kind is to be ignored, not an error.

## What an app may do

Read. Version 1 gives an app no way to act: deploying, stopping and deleting stay in FEMME's
own panel.

## Building an app

An app with its own screen is a shared library (`libtown.so`). FEMME loads it, gives it a
surface inside FEMME's window and the feed above, forwards the mouse and keyboard, and
unloads nothing until FEMME quits. The library draws on its own thread, straight to the
compositor, at the display's rate.

Everything for writing one is in `femme-app/`, a cargo workspace of its own (Bevy is several
hundred crates; it is never built by FEMME's own workspaces):

| Folder | Crate | What it is |
| --- | --- | --- |
| `abi/` | `femme-app-abi` | The contract: seven C functions and their types. `abi/femme_app.h` is the same contract for an app not written in Rust. |
| `sdk/` | `femme-app` | For the author: a Bevy app becomes a FEMME app in one line. |
| `host/` | `femme-app-host` | For a host: loads a library, refuses another contract version, calls it, and (feature `wayland`) makes the rectangle inside the host's own window that the app draws on. FEMME's desktop and the runner both use it. |
| `runner/` | `femme-app-run` | Opens an app in an ordinary window, with no FEMME. |
| `examples/reference/` | `femme-app-reference` | The smallest complete app: copy from it. |
| `sample-feed.json` | | A feed of made-up apps in every status, shaped exactly like the daemon's. |

FEMME's desktop shows an app in the centre of its window: `open screen` on the app in the
apps card (docs/desktop-ui.md, "An app's own screen"). On Wayland only, for now.

### Telling FEMME about your app

An app with a screen is an app like any other in the registry (docs/apps.md), with a manifest
that says it is FEMME's own and where its library is:

```sh
femmed apps new town
femmed apps edit town source.type=femme title=Town screen.lib=~/town/target/release/libtown.so
```

The path is one on the machine FEMME's desktop runs on. `~/` is that machine's home; any other
relative path is refused; a file that is not there, or is not a FEMME app of this version, is
said in the centre in words. In the feed such an app has `source: "femme"`, an empty `status`
(it runs on no machine, so it is neither up nor down: `Status::FemmeApp`, the words
`FEMME app`) and `has_screen: true`.

### An app in three files

`Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
femme-app = { path = "../femme-app/sdk" }
bevy = { version = "0.20.1", default-features = false, features = [
    "default_app", "3d_bevy_render", "ui_bevy_render", "picking", "default_font",
] }
```

`src/lib.rs`:

```rust
use bevy::prelude::*;
use femme_app::prelude::*;

fn build(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, redraw);
}

fn redraw(feed: Res<Feed>, mut changed: MessageReader<FeedChanged>) {
    for change in changed.read() {
        info!("{} apps, {} new events", feed.apps.len(), change.events.len());
    }
}

femme_app::export!(build);
```

Build and run (from `femme-app/`, for the reference app):

```sh
cargo build --workspace
cargo run -p femme-app-run -- target/debug/libfemme_app_reference.so
```

Always build with `--workspace` (or always with the same `-p` list): cargo compiles Bevy
again for each different set of packages, ten minutes a time. The workspace's dev profile
optimises Bevy fully, so a debug build runs at a real frame rate.

### What the bed has done before `build` runs

- Added Bevy's `DefaultPlugins` for the features in your `Cargo.toml`. Do not add them again.
- Put Bevy's primary window on FEMME's surface: there is no winit, and no window of your
  own to open. Leave Bevy's `bevy_winit` feature off (its `default_platform`, `3d`, `2d` and
  `ui` feature sets turn it on: use the lists above instead). `Res<FemmeWindow>` is the
  window entity; cameras and UI target it by default.
- Filled `Res<Feed>` with the first feed, so startup systems can already read the apps.
- Set the asset folder to `assets` next to the library (`FEMME_APP_ASSETS=<folder>` overrides
  it while developing). Bevy's default, next to the executable, would be FEMME's folder.

### What your systems get

| You use | It is |
| --- | --- |
| `Res<Feed>` | The feed, typed: `apps` (each with `status()`, `name()`), the last 200 `events`. Unknown fields are ignored, missing and null ones are defaults. |
| `MessageReader<FeedChanged>` | One message per feed that arrived, the first included, with the events it brought. |
| `Res<Intents>` | `intents.open_app(id)`: ask FEMME to show that app's card. |
| Bevy's own input | `ButtonInput<KeyCode>`, `ButtonInput<MouseButton>`, `AccumulatedMouseScroll`, `PinchGesture`, the window's cursor position, and picking (`On<PointerClick>`). FEMME's events arrive as these. |
| `Res<Modifiers>` | Shift, Ctrl, Alt and Super as FEMME reported them with the last event. |

Show a status as a colour and a word (`Status::label()`), never as a colour alone.

Keys: `KeyCode` is the key's place on the keyboard. The runner sends the real place. FEMME's
desktop only knows the letter a key types, so it sends the place that letter has on a US
keyboard, and no place at all for a letter that keyboard lacks (`ş`). Movement on W, A, S, D
then works on a US or Turkish-Q layout; read typed text from `KeyboardInput::text`, not from
`KeyCode`. FEMME's own chords (ctrl-shift-b and the like) keep working while your app has the
keyboard, and your app sees those keys too.

The wheel: one notch is one line, in FEMME and in the runner. Positions are physical pixels
from your surface's corner.

### The runner

```
femme-app-run <library> [--feed <file>] [--size WxH] [--scale f]
              [--seconds n] [--cycles n] [--script] [--inside below|above]
```

- `--feed <file>`: your own feed instead of the sample. Edit the file while the app runs and
  the app is handed the new feed.
- `--scale 1.25`: tell the app the display scale is 1.25 on a monitor where it is not.
- `--cycles 50 --seconds 2`: start and stop the app 50 times in one process; the memory in
  use and the thread count are printed after every stop.
- `--script`: send a fixed set of events (wheel, keys, clicks across the window) with no
  one at the mouse.
- `--inside below`: show the app the way FEMME does, in a rectangle of a window the runner
  draws itself, under that window and seen through a hole (a block of the runner's own is drawn
  over the app, as a card of FEMME's would be). `--inside above` puts the app over the window.
  Wayland only. With `--script` the rectangle moves and changes size after six seconds.

It prints every intent the app raises and every resize it forwards. Three variables help
when measuring: `FEMME_APP_STATS=1` (a line a second: frames per second, size, input events),
`FEMME_APP_SCREENSHOT=<file.png>` (one picture of the app's own frame after two seconds),
`FEMME_APP_NO_VSYNC=1` (draw as fast as possible, to see how much room there is).

### What an app may and may not do

- **It reads the feed and raises intents.** Version 1 has one intent, "open app `<id>`":
  FEMME opens that app's card over your screen. An app cannot deploy, stop or delete anything,
  and cannot ask FEMME to.
- **There is no secret to find.** The feed holds no variable, no name of one and no note.
  An app is given nothing else: no token, no socket to the daemon.
- **It must not end the process.** `std::process::exit`, an abort or a crash in native code
  closes FEMME's window with it. A panic is caught: the app stops, FEMME goes on and shows
  the panic's words where the app was. Send Bevy's `AppExit` to end on purpose; FEMME then
  shows "the app ended" there until the person closes the screen. Build with unwinding
  panics (the default).
- **It runs on its own thread, one app per library at a time.** The functions FEMME calls
  return at once; the work happens on the app's thread.
- **It stays loaded.** Bevy's worker threads live as long as the process, so the library is
  never unloaded and its GPU device is kept between runs. Closing the screen frees the
  swapchain and everything the app made; a rebuilt library is picked up when FEMME restarts.
- **Hidden means stopped.** FEMME stops the app when its screen is closed or its window is
  hidden (on no visible workspace), and starts it again from nothing when it is shown: keep
  no state you cannot rebuild from the feed.
- **FEMME may draw over it.** Your surface is under FEMME's window, seen through a hole: a
  card or a menu of FEMME's that overlaps your screen is drawn over it. The outermost pixel
  of your surface on every side is under FEMME's own edge.

### Trust

An app is native code inside FEMME's desktop process. There is no sandbox: it can read and
do whatever FEMME can, and a crash in it is a crash of FEMME's window (chats live in the
daemon, so the window is all that is lost). Loading a library is a decision to trust its
author completely. That is right for your own apps and wrong for a stranger's.

### The contract, for an app not written in Rust

`femme-app/abi/femme_app.h` is complete and commented; `femme-app/abi/src/lib.rs` has the
full text of every rule. In short:

```c
uint32_t  femme_app_abi(void);                 /* must equal FEMME_APP_ABI, or the library is refused */
FemmeApp *femme_app_start(const FemmeSurface *surface, FemmeSize size,
                          const uint8_t *feed_json, size_t feed_len);   /* NULL: did not start */
void      femme_app_resize(FemmeApp *app, FemmeSize size);              /* physical pixels, scale */
void      femme_app_input(FemmeApp *app, const FemmeInput *event);      /* pointer, wheel, pinch, keys, focus */
void      femme_app_feed(FemmeApp *app, const uint8_t *feed_json, size_t feed_len);
size_t    femme_app_intent(FemmeApp *app, uint8_t *buf, size_t cap);    /* 0: nothing asked */
void      femme_app_stop(FemmeApp *app);       /* returns when the surface is no longer used */
```

FEMME calls all seven from its UI thread; the app draws on a thread of its own, on the
Wayland `wl_surface` (or X11 window) in `FemmeSurface`, which stays valid from start until
stop has returned. Text is UTF-8 with a length. An intent is one JSON object:
`{"v":1,"kind":"open_app","app":"<id>"}`, or `{"v":1,"kind":"close","reason":"..."}` from an
app that cannot go on.
