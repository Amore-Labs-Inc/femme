# The Exposure team board in FEMME

The task board of the Exposure team (`exposureai.org/team`) can be read and changed from FEMME:
by you in the desktop's `team board` panel (right rail), and by any agent or person on the box
with `femmed team`.

## The key

Exposure answers the board's routes to an admin API key. Mint one at
`exposureai.org/admin/settings` and save it on the daemon's machine:

```
mkdir -p ~/.config/exposure && chmod 700 ~/.config/exposure
cat > ~/.config/exposure/key      # paste the key, Enter, Ctrl-D
chmod 600 ~/.config/exposure/key
```

`EXPOSURE_API_KEY` in the daemon's environment wins over the file. The key never leaves that
machine: an app asks its daemon, and the daemon asks Exposure. Whoever the key was issued to is
who the board records as the author of a change. Without a key every call answers 503 and says
so.

## Commands

```
femmed team                      # open tasks: id, status, whose, due, title
femmed team --all                # with the done ones
femmed team add "Pricing page" --due 2026-12-20 --for dora
femmed team set 0e50 --status done --output https://…
femmed team set 0e50 --title "…" --due none --notes "…"
```

A task is named by the start of its id. `--status` is `todo`, `in_progress` or `done`.

## For an app

`Req::BoardApi` with a path under `/api/team/` is Exposure's `/team/api/` route of the same name,
with the same method, body, status and answer: `GET /api/team/tasks`, `POST /api/team/tasks`,
`PATCH /api/team/tasks/<id>`, and the rest of `app/team/api/` in the Exposure repository. A path
that is not a plain route of the board is refused with 404. Changes are counted in the usage log
as `team board: change`; reads are not.
