# API: use FEMME from a chat bot or another agent

You do not need a terminal at all. A chat bot you already talk to (on WhatsApp, say) can hand FEMME tasks through its API: make it a key on the board, give it `$BOARD_URL/api/openapi.json`, and it sends a task, reads Claude's short report and relays your yes or no (push or discard). If the bot runs on another machine, turn on the public board (`BOARD_PUBLIC=1`). Details below; [`examples/api-client.sh`](../examples/api-client.sh) is a minimal working client.

## Example: Instinct on WhatsApp

This is how we use FEMME every day. [Instinct](https://instinct.com/) is an agent we talk to on WhatsApp; it runs our coding agents through this API.

1. You write to Instinct on WhatsApp: "in example-org/example-repo, fix the signup form".
2. Instinct sends the task to FEMME with its own API key (`POST /api/agents/instinct`).
3. FEMME opens Instinct's standing Claude Code session on the server, or reuses it: it clones the repo and hands Claude the task.
4. Claude does the work end to end and runs the checks. It does not push. It writes a short report for a reader who is not a programmer: what changed for you, what was checked, what needs your decision.
5. Instinct reads the report (`GET /api/agents/instinct`) and sends it to you on WhatsApp.
6. You answer "yes" or "no". Instinct passes that on: `push` commits and pushes the changes, `discard` throws them away.

Nothing reaches your repo without your yes. You can also watch the session live: it shows on the board's Terminals tab, tagged `instinct`, and you can step in there.

Any other bot or agent works the same way: give it a key and the [OpenAPI document](#how-it-works). [`examples/api-client.sh`](../examples/api-client.sh) does the same steps from a shell.

## How it works

Another agent (a chat bot, say) gets one standing Claude Code session on the box, reused for all its tasks, so the board is not filled with one terminal per task. Make it a key on the accounts page (**API keys**, name it, copy the key: it is shown once) and hand over the key with `$BOARD_URL/api/openapi.json`, an OpenAPI 3 document written for a program to read: auth, each route with an example, errors, what is safe to retry. **revoke** next to a key ends it at once; keys live in `~/.local/state/femme/api-keys.json`.

To push as the other person rather than as the box's GitHub login, put their GitHub account on the key: **connect GitHub** next to it shows a one-time code; they enter it at github.com/login/device signed in as themselves (the usual `gh auth login`, in a config dir of its own, so the box's login is untouched), and the key gets their token, name and GitHub noreply address. Or paste a token when making the key (a fine-grained PAT for the repo, Contents: read and write; the name and address come from GitHub). The repos that key's sessions clone are fetched and pushed with the token (it sits in that clone's `.git/config`, so the session's Claude can read it: it works on their behalf anyway) and commits carry the name. Set again on every open, so connecting again takes over; a key without an account hands the clone back to the box's `gh`.

- `POST /api/agents/<name>` `{"text": "...", "repo": "example-org/example-repo"}` sends a task. When nothing runs under that name, the repo is cloned to `~/femme-work/<name>`, Claude starts there in a workspace labelled with the name (its trust question answered yes: the folder was the caller's choice), and a standing brief goes before the text: do each task end to end and check it, but leave the changes uncommitted; no PRs. The session shows on the Terminals tab like any other, tagged `instinct`, so you can watch or step in. These sessions run in a herdr session of their own (`instinct`, kept up by `herdr-instinct.service`): on the laptop, `herdr machine add agentbox --label "Instinct" --remote-session instinct` lists them as a machine tab of their own next to agentbox.
- `POST /api/agents/<name>/push` is the owner's yes: Claude commits the task's changes as one commit and pushes onto `push` (default `main`, set when the session was opened). `POST /api/agents/<name>/discard` is the no: the changes are thrown away. Both take an optional `{"text": "..."}` note from the owner. So a task is: send it, read the report, relay the owner's answer.
- `GET /api/agents/<name>` returns `status`, the screen as text, and once Claude stopped a `message` read off the clone: `changes created and pushed to example-repo` (with `pushed: true` and the commit) when the tree is clean and HEAD is on the branch and moved since the task was sent; `changes ready, not pushed to main: read the report, then POST /api/agents/<name>/push or /discard` at the normal end of a task; or that it finished with nothing new. `report` is Claude's own account of the task, written to `~/.local/state/femme/report-<name>.md` when it finishes, for a reader who is not a programmer: the brief asks for everything in a form a reader with ADHD takes in at a glance (the point first, short lines, bullets) and the report to be one line on what the change does for them plus up to five bullets on what they will notice, what was checked and what is left open or needs their decision, with no file names or code. `DELETE` closes the session.
- A key also reaches the other terminals: `GET /api/terminals` lists every one (the box's, its own, the laptop's while linked), `GET /api/terminals/<pane>` reads one (status and screen as text), `POST /api/terminals/<pane>/prompt` sends the agent in it a whole message, and `/api/terminals/<pane>/input` types raw keys (answering Claude's own prompts). So the other agent can ask a running session what it did, or hand it a task, and read the answer off its screen; it cannot open or close terminals here, only its own under `/api/agents`. A key sees every screen, the laptop's included while it is linked.
- A key reaches those routes, `/api/ping`, `/api/openapi.json` and `/api/agents/<name>` with its `/push` and `/discard`. Everything else answers 403 to it.

## The models a chat starts on

`GET /api/models` answers the newest model of each Claude family, as the nightly model check last found them ([claude-updates.md](claude-updates.md), step 0): `{"claude":{"opus":"claude-opus-5-6","sonnet":"claude-sonnet-5-6","haiku":"claude-haiku-5-5","fable":"claude-fable-5-2"}}`. A chat made with a bare family (`opus`), or a Claude chat made with no model, runs on that id; a full id (`claude-opus-5-5`) is taken as written. The desktop and phone apps read the same list over their own connection to name the versions in their model menus.
