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
| `status` | `up`, `down`, `stopped`, `error`, `deploying`, `scheduled` (a timer starts it), `unreachable`. |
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
