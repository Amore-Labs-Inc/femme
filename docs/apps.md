# Apps

Every app you run, wherever it runs, in one list: what it is, where it is, whether it is up and
whether anything used it in the last 30 days. The same list serves you (`femmed apps`, the apps
card in the desktop, Box → Apps on the phone) and every agent, so nobody has to be told where
things are.

This page describes what exists today: the registry, the log of what happens to the apps, their
environment in the key vault, and acting on an app (deploy, restart, a command inside it, its
logs, its domains), and deleting one, which is yours alone. The feed that a FEMME app with its
own screen reads is in docs/femme-apps.md.

## Where apps are looked for

`~/.config/femme/apps/hosts.toml` names the machines. Without it nothing is looked at and no
command runs anywhere.

```toml
[host.darkosxl]
ssh = "darkosxl"                    # empty: this machine
dokploy = "http://127.0.0.1:3000"   # its Dokploy panel, as that machine reaches it
dokploy_key = "DOKPLOY_API_KEY"     # the key in the vault (docs/keys.md) the panel answers to

[host.agentbox]                     # this machine: its containers and its own services
units = ["extra-unit"]              # more systemd user units than the ones in ~/.config/systemd/user
system_units = ["caddy"]            # systemd system units that are apps
caddy = true                        # read its Caddyfile for the domains (the default)
caddy_log = "/var/log/caddy/access.log"   # its access log, for request counts (see In use)

[aws]
regions = ["eu-central-1", "eu-north-1"]
```

The sources:

- **Dokploy**: every application and compose of the panel, asked through its API from the
  host itself (`curl` there, the key on stdin, never in an argument).
- **Docker**: the containers of a host, one app per Swarm service, compose project or lone
  container. A Dokploy app takes its own containers: what Docker says is the truth about
  whether it runs, so an app Dokploy calls deployed with no container shows as `down`.
- **systemd**: the services you installed yourself on a host (the unit files in
  `~/.config/systemd/user`), plus the ones `units` and `system_units` name. A service that a
  timer starts shows as `scheduled`.
- **AWS**: every EC2 machine of the regions named, by its Name tag, with when it last ran.
  Terminated machines are left out.
- **Caddy** is not a source of apps but of their addresses: a site that sends to a local port
  gives its domain to the container published on that port.

The daemon looks every two minutes; a look takes a few seconds and is kept for three minutes, so
`femmed apps` answers at once (`--fresh` looks again now). The sources of one machine are asked
side by side, and one look runs at a time. Only the names of environment variables are kept,
never a value.

## In use

An app counts as in use when one of these holds, and the list says which:

- it was asked for over the web in the last 30 days (the count of requests, see below),
- it was deployed in the last 30 days,
- it was made in the last 30 days,
- it ran in the last 30 days (a machine that is stopped now, a service a timer starts),
- it is up and has received more than 1 MB since it started,
- it received more than 1 MB over the last 30 days. Each look adds what an app's containers
  received since the look before to the day's sum (`usage.json` in the state folder, 45 days).

`femmed apps` lists the apps in use; `--all` adds the rest.

Requests are counted from the proxies' access logs, where a host names one: `traefik_log` (the
JSON access log of Dokploy's Traefik) or `caddy_log` (Caddy's). Each look takes the log, empties
it and adds the count per site to the day's sum, so the log never grows; a site's count goes to
the app that has that domain. The logs are set to keep the site, the status and the time only:
no address, no path, no header. Counting starts the day the logs are switched on.

## Manifests

What discovery cannot find out is kept in a manifest, one file per app in
`~/.config/femme/apps/<id>.toml`: its title, whose it is, its group (`mail`), its admin CLI and
the notes an agent needs. Every app has the same fields; `femmed apps new <id>` writes the
template with what each field is for. A manifest names its app by `[source]` (`type`, `host`,
`name`), so it survives a redeploy. No secret goes in a manifest.

A FEMME app with its own screen (docs/femme-apps.md) is a manifest alone: `source.type = "femme"`
and `[screen] lib` naming its library, a path on the machine the desktop runs on (the app's page
gives it as `screen.lib`). It runs on no machine, so no look finds it; it is listed
with the apps in use, and the desktop's apps card opens its screen.

An app that was found and has no manifest still shows, under an id made from its name.
`femmed apps adopt` writes a manifest for each of those. The folder is a git repository: every
change `femmed` makes is a commit, so an agent's edit can be read and undone.

An app with `admin.cli = "none"` (or none written) shows as **no admin CLI**, and
`femmed apps --no-admin` lists those: they are administered through `femmed apps exec` alone.

## Commands

```
femmed apps [--all] [--fresh] [--json]   id, status, where, why it counts as in use, its domain
femmed apps --no-admin [--all]           only the apps that have no admin CLI
femmed apps show <id> [--json]           one app: domains, repo, env names, admin CLI, notes
femmed apps notes <id>                   the notes kept about it
femmed apps notes <id> --append "…"      add a line (or --set "…" to replace them)
femmed apps edit <id> field=value …      title, org, group, kind, admin.cli, admin.where,
                                         admin.service, repo.path, repo.github, health.url
femmed apps new <id>                     a manifest for an app discovery does not find
femmed apps adopt                        a manifest for every app found that has none
femmed apps doctor                       what could not be reached or matched
femmed apps events [--last N] [--json]   what happened lately: deployed, down, up, made, removed

femmed apps deploy|redeploy <id>         a Dokploy app: fetch and build, or build what it has
femmed apps restart|stop|start <id>      a Dokploy app, a container, a service, a machine
femmed apps exec <id> [--service S] [--user U] -- <command>
                                         a command inside its container, or on its host for a service
femmed apps admin <id> -- <arguments>    its admin CLI (admin.cli of its manifest)
femmed apps logs <id> [--tail N] [--since 1h] [-f] [--service S]
femmed apps domains <id>                 a Dokploy app's domains
femmed apps domains <id> add HOST [--port N] [--service S]   with a certificate
femmed apps domains <id> rm HOST

femmed apps secrets import               every Dokploy app's environment into the vault
femmed apps env <id>                     its variables: names, and values that are not secrets
femmed apps env <id> set NAME            the value from stdin; or --from-key KEY (a vault key),
                                         --from app:NAME (another app's), --generate 32
                                         (--secret / --plain, --no-deploy)
femmed apps env <id> rm NAME             (--no-deploy)
femmed apps env <id> secret NAME         mark it a secret (the other way is yours, in the apps)
femmed apps env <id> undo                the change before, put back
femmed apps env <id> sync [--pull|--push]   settle a variable changed on both sides
femmed apps env <id> run -- <command>    a command here with the app's variables
```

## Acting on an app

`exec` goes into the app's running container (`docker exec`, as root unless `--user`); for a
compose app `--service` picks which. For a service on a host it runs the line there. One word
after `--` is a shell line, several are a program and its arguments. `admin` is the same with
the program the manifest names (`admin.cli`, in `admin.service`, on the host when
`admin.where = "host"`); an app with `admin.cli = "none"` answers that it has none. Everything
these three print passes through the scrub: each secret FEMME holds (the vault's keys and every
app's secret variables) comes out as `[ITS_NAME]`, in plain, base64, hex, percent and
JSON-escaped form. `exec`, `admin` and `logs` run in the `femmed` you typed, not in the daemon,
so they work while it is down.

`restart` of a Dokploy application is the panel's reload (the service starts again with the
environment as saved); a compose is stopped and started. Outside Dokploy it is `docker restart`,
`systemctl restart` or a reboot of the machine.

A Docker app that is a Swarm service is scaled to nothing and back, or updated in place; a
compose project or a lone container has its containers stopped, started or restarted.

Two things are refused. FEMME never stops the machine it runs on. And a machine that carries
other apps (the Dokploy host) is stopped or rebooted only by you, from the desktop or the phone:
an agent's `femmed apps stop` on it answers why not.

## In the desktop and on the phone

The desktop's apps card (the `▦` button in the right strip; docs/desktop-ui.md) lists the apps
by whose they are and where they run, and opens one: its state, its actions, its environment
(a secret is shown for 30 seconds on the eye button), its domains, its notes, what happened to
it, its logs, and the delete row. Its `keys` tab is the key vault. The phone has the same under
Box → Apps (`mobile/DESIGN.md`), with a secret behind Face ID.

When an app goes down, starts failing or does not deploy, the daemon sends a push
(`<app> is down`) the way it does for a chat that needs you (docs/notifications.md). An app
that is stopped on purpose is not a push.

## Deleting an app

There is no `femmed apps delete`, and no tool an agent has deletes. The desktop and the phone
have a delete row on an app's page: it says what goes, and asks you to type a sentence with the
app's name (`delete exposure-ai and its domains for good`). The route,
`POST /api/apps/<id>/delete` with `{"confirm": "<the sentence>", "volumes": false}`, answers an
enrolled desktop or phone and nothing else.

- **A Dokploy app**: its service, its domains and its record in the panel. Its data (the
  volumes) stays unless you tick the box.
- **A Docker app** outside Dokploy: its containers, or the Swarm service.
- **A machine** on AWS: terminated, its spot request cancelled first (AWS starts a machine
  again whose request is left open). Disks that are not set to go with the machine stay.
- **Not deleted from FEMME**: a systemd service (stop it), a machine that `hosts.toml` names
  (it carries apps) and the machine FEMME runs on.

The manifest moves to `_deleted/` in the manifests' folder. The app's variables leave the vault
but stay sealed in `apps/secrets-deleted.json` for 30 days, so a wrong delete can be rebuilt by
hand; after that they are dropped. The events say `deleted`, with the device that did it.

## Secrets

`femmed apps secrets import` reads every Dokploy app's environment and seals it in the vault
(`apps/secrets.json` in the state folder, the same key and cipher as `femmed keys`,
docs/keys.md). Dokploy is only read. From then on the vault is where you and the agents change
a variable, and Dokploy is told.

- **Masked.** A variable is a secret when its name says so (`KEY`, `TOKEN`, `SECRET`,
  `PASSWORD`, `HEADERS`, `CODE` and so on), when its value looks like one (a URL with a password in it, a long
  random string) or when you flag it; a `NEXT_PUBLIC_` name never is. `femmed apps env <id>`
  prints a secret as `•••• (secret, 43 chars)`; a plain one (`PORT`, `NEXT_PUBLIC_SITE_URL`) in
  full. No command and no route an agent can call answers a secret's value.
- **Set without seeing.** An agent sets a value it never reads: `--generate 32`, `--from-key
  STRIPE_KEY` (a key of the vault), `--from other-app:NAME`, or stdin. A value taken that way is
  a secret whatever its name is. The first change to an app the vault does not know takes in
  what Dokploy has for it first.
- **Written back.** A change is written to Dokploy with what that app needs to pick it up: a
  restart, or a redeploy for a compose and for a build-time name (`NEXT_PUBLIC_`, `VITE_`,
  `PUBLIC_`). `--no-deploy` writes it and leaves the app as it runs. `undo` puts the values of
  before the last change back, the same way.
- **Both ways.** Each look compares Dokploy's environment with the vault's and with what both
  held last time. A variable changed only in Dokploy's panel is taken into the vault
  (`env_drift` in the events); one changed only in the vault is written at the next push. One
  changed on both sides waits (`env_conflict`): `femmed apps env <id> sync --pull` takes
  Dokploy's, `--push` the vault's.
- **Shown to you only.** `POST /api/apps/<id>/env/<NAME>/reveal` answers the value to an
  enrolled desktop or phone and to nothing else, and writes `secret_revealed` in the events.
  Making a secret plain is the same thing and has the same rule.
- **Used.** `femmed apps env <id> run -- <command>` runs a command on this machine with the
  app's variables in its environment, its output scrubbed like `femmed keys run`.

What this does not do: agents on the box run as you, so `ssh` to a host and `docker inspect`
there print an app's environment with no scrub in the way, and Dokploy keeps its own copy of
every value. Masking stops a secret landing in a transcript by accident; it is not a wall.
The scrub replaces values it holds: a secret that an app prints cut in pieces, or one FEMME
was never given, passes.

## Events

Each look is compared with the one before, and what changed is written down, numbered
(`events.jsonl` in the state folder, the newest 5,000): `created`, `removed`, `up`, `down`,
`stopped`, `error`, `deploying`, `deployed`, `deploy_failed`, `env_changed` (names only),
`domain_changed`, and what was done through FEMME, with who did it: `env_imported`,
`env_drift`, `env_conflict`, `secret_revealed`, `deleted`, and `action` (`restart by chat 01ABC`). A machine that could not be reached in a look says nothing about its apps in
that look, so an ssh hiccup is not a wave of `removed`. `GET /api/apps/events?since=<rev>&last=<n>`
answers the events after a number.

The apps ask the daemon the same things: `Req::BoardApi` with `GET /api/apps` (`?all=1`,
`?fresh=1`), `GET` and `PATCH /api/apps/<id>`, `POST /api/apps/adopt`, `POST /api/apps/new`,
`GET /api/apps/events` (`?since=<rev>&last=<n>&app=<id>`), `GET /api/apps/feed`
(docs/femme-apps.md), `GET /api/apps/<id>/logs?tail=200` (the lines, scrubbed),
`POST /api/apps/<id>/domains` (`{"host", "port", "service"}`) and
`DELETE /api/apps/<id>/domains/<host>`, `POST /api/apps/<id>/delete`,
`GET /api/apps/vault` (the vault's keys by name) and `POST /api/apps/vault/<NAME>/reveal`
(one's value, to a device only),
`POST /api/apps/<id>/action` (`{"action": "restart"}`),
`POST /api/apps/secrets/import`, and under `/api/apps/<id>/env`: `GET`, `PUT`
(`{"name", "value" | "from_key" | "from" | "generate", "secret", "deploy"}`), `DELETE /<NAME>`,
`POST /undo`, `POST /sync` (`{"side": "pull" | "push"}`), `POST /<NAME>/reveal`,
`POST /<NAME>/flag` (`{"secret": true}`). `GET /api/apps/<id>` also says which actions the app
has (`actions`) and what deleting it would take (`delete`: the sentence, what goes, whether
there is data to keep; `null` when FEMME does not delete it). The daemon knows which device asks; the `femmed` CLI
counts as an agent.
An older daemon answers that the path is not one of its own.

## How agents know

Every agent on the box reads a short fixed note at the start of each chat,
`server/rules/femme.md`: FEMME runs here, its CLI is `femmed`, and the apps, keys, team board,
other chats, mail and calendar live in FEMME. It names no app but mail, as the example. An agent
finds the rest with `femmed apps` and `femmed apps show <id>`.

`server/bootstrap.sh` writes it on every deploy, to the file each harness reads by itself:

| Harness | File |
| --- | --- |
| Claude Code | `~/.claude/rules/femme.md` (a copy) |
| Codex | `~/.codex/AGENTS.md` |
| pi | `~/.pi/agent/AGENTS.md` |
| opencode | `~/.config/opencode/AGENTS.md` |
| Antigravity (`agy`) | `~/.gemini/GEMINI.md` |

In the last four the note sits between `<!-- femme start -->` and `<!-- femme end -->`, and
only those lines are rewritten: what else the file holds (Codex's RTK rule, the `pc` note in its
own `femme pc` block) stays. A harness that is not installed is skipped. To change the text,
edit `server/rules/femme.md` and push: the next deploy rewrites all five.
`sh server/test/rules.sh` tests the function that keeps the blocks.
`sh server/test/claude-settings.sh` tests the filter that keeps `~/.claude/settings.json`
(`server/claude-settings.jq`).

## Testing without the real machines

`FEMME_APPS_SSH` names a program to run in place of `ssh`. The test
`a_look_asks_the_panel_and_docker_over_ssh_and_no_value_is_kept` (`crates/femmed/src/apps/tests.rs`)
uses a script that answers as the panel and Docker would;
`secrets_go_into_the_vault_are_masked_written_back_and_shown_only_to_the_user` uses one that
remembers what is saved to it. For a look at the real machines that
touches no live state, run the built `femmed apps` with `HOME` and `FEMME_STATE` pointed at
scratch folders that hold a `hosts.toml` and the panel's key.
