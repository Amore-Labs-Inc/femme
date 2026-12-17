# Apps

Every app you run, wherever it runs, in one list: what it is, where it is, whether it is up and
whether anything used it in the last 30 days. The same list serves you (`femmed apps`, later a
panel in the desktop and a screen on the phone) and every agent, so nobody has to be told where
things are.

This page describes what exists today: the registry and its read side. Changing an app
(environment variables, deploys, exec) comes next.

## Where apps are looked for

`~/.config/femme/apps/hosts.toml` names the machines. Without it nothing is looked at and no
command runs anywhere.

```toml
[host.darkosxl]
ssh = "darkosxl"                    # empty: this machine
dokploy = "http://127.0.0.1:3000"   # its Dokploy panel, as that machine reaches it
dokploy_key = "DOKPLOY_API_KEY"     # the key in the vault (docs/keys.md) the panel answers to

[host.agentbox]                     # this machine: its Docker containers
```

Two sources so far:

- **Dokploy**: every application and compose of the panel, asked through its API from the
  host itself (`curl` there, the key on stdin, never in an argument).
- **Docker**: the containers of a host, one app per Swarm service, compose project or lone
  container. A Dokploy app takes its own containers: what Docker says is the truth about
  whether it runs, so an app Dokploy calls deployed with no container shows as `down`.

A look takes a few seconds and is kept for a minute (`--fresh` looks again now). Only the names
of environment variables are kept, never a value.

## In use

An app counts as in use when one of these holds, and the list says which:

- it was deployed in the last 30 days,
- it was made in the last 30 days,
- it is up and has received more than 1 MB since it started.

`femmed apps` lists the apps in use; `--all` adds the rest.

## Manifests

What discovery cannot find out is kept in a manifest, one file per app in
`~/.config/femme/apps/<id>.toml`: its title, whose it is, its group (`mail`), its admin CLI and
the notes an agent needs. Every app has the same fields; `femmed apps new <id>` writes the
template with what each field is for. A manifest names its app by `[source]` (`type`, `host`,
`name`), so it survives a redeploy. No secret goes in a manifest.

An app that was found and has no manifest still shows, under an id made from its name.
`femmed apps adopt` writes a manifest for each of those. The folder is a git repository: every
change `femmed` makes is a commit, so an agent's edit can be read and undone.

An app with `admin.cli = "none"` shows as **no admin CLI**.

## Commands

```
femmed apps [--all] [--fresh] [--json]   id, status, where, why it counts as in use, its domain
femmed apps show <id> [--json]           one app: domains, repo, env names, admin CLI, notes
femmed apps notes <id>                   the notes kept about it
femmed apps notes <id> --append "…"      add a line (or --set "…" to replace them)
femmed apps edit <id> field=value …      title, org, group, kind, admin.cli, admin.where,
                                         admin.service, repo.path, repo.github, health.url
femmed apps new <id>                     a manifest for an app discovery does not find
femmed apps adopt                        a manifest for every app found that has none
femmed apps doctor                       what could not be reached or matched
```

The apps ask the daemon the same things: `Req::BoardApi` with `GET /api/apps` (`?all=1`,
`?fresh=1`), `GET` and `PATCH /api/apps/<id>`, `POST /api/apps/adopt`, `POST /api/apps/new`.
An older daemon answers that the path is not one of its own.

## Testing without the real machines

`FEMME_APPS_SSH` names a program to run in place of `ssh`. The test
`a_look_asks_the_panel_and_docker_over_ssh_and_no_value_is_kept` (`crates/femmed/src/apps/tests.rs`)
uses a script that answers as the panel and Docker would. For a look at the real machines that
touches no live state, run the built `femmed apps` with `HOME` and `FEMME_STATE` pointed at
scratch folders that hold a `hosts.toml` and the panel's key.
