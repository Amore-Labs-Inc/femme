# Notifications

FEMME pushes a notification to your phone when an agent needs you (it is waiting for an answer) or is done. It uses [ntfy.sh](https://ntfy.sh), free and with no account.

1. Install the **ntfy** app (iOS or Android).
2. Subscribe to the `NTFY_TOPIC` from your `.env`. `install.sh` made a random one.

Anyone who knows the topic can read your notifications, so keep it secret. To use your own ntfy server instead, set `NTFY_URL` in `.env` (and change the URL in `server/notify.sh`).

ntfy.sh takes 250 messages a day from one server address without an account, and refuses the rest until it starts a new count, once a day (seen at about 22:20 UTC, not at midnight). FEMME asks it how many are left and saves the last ones, so a chat that needs you still gets through. For turns you did not begin (of a manager woken by others, or of a worker) it stops sending "finished" with 150 left, and with 100 left also when the router is not sure whether they ask. Your own turns are sent until 40 are left. When the router is silent and a turn looks like a question, it is sent until 20 are left. "needs you" and "asks you" are sent to the end. A manager's `DONE:` report counts as your own turn. Each push goes to `NTFY_TOPIC` and to every phone that turned on "Push through ntfy" in the FEMME app, and each of those counts. A question is whole in the message, up to ntfy's 4,096 bytes, and its start is the title.

When the day is used up all the same, the questions refused that day are not lost: when ntfy starts its new count, one push says "3 chats wait for you" and names them. Chats you opened or answered meanwhile are not counted. One that others made go on is: you have still not seen what it asked. It comes at a normal priority. If the new count starts in a phone's quiet hours, it waits for their end and counts then; nothing comes when no chat waits any more.

"finished" is not sent for a chat that belongs to a manager in the org chart when that manager gave it the work (or started it): the manager tells you what came of it, and the manager's own "finished" is sent. It is sent when you wrote to the chat yourself, when the manager has no chat, and when the turn failed. Neither a restart of FEMME nor a compaction changes whose the work is. When it waits on a question tool ("needs you") that is always sent. When its turn ends with a question in plain text ("asks you"), that is sent unless the turn wrote to its manager with `femmed send`: then the question is with the manager.

A manager is often woken by a worker's report or a background result. When such a turn, which you did not start, just ends, your phone gets at most one "finished" an hour for that manager: the first at once, the others in that hour not at all. A turn you started, a question, a turn that may ask, a turn that failed and a manager's report that closes a job (it begins with `DONE:`) are not held back by this. A restart of FEMME does not start the hour again.

The steps FEMME runs to compact a chat (`/effort`, `/compact`) send nothing unless one fails.

"asks you" is a turn that ended with a question in plain text. It goes to every phone that takes "needs you" or "finished". The [router](router.md) reads the end of the answer. When it is not sure, the push says "finished" but goes to the phones that take "needs you" too. For a worker at its manager's work an ending the router is not sure of is not sent at all. When the router does not answer, a question mark or a list to pick from in the last lines counts as not sure, and anything else as a plain "finished"; the first is then sent for a worker too. The last 20 messages of a day are only for "needs you" and "asks you".

A chat that asked, and that you neither opened nor answered since, sends no second "asks you" within an hour. "needs you" (a permission, or a question that stops the chat) is always sent.

"failed" is a turn that ended with an error. When a manager's worker fails at work that is not yours, its manager gets a line in its chat instead, and you hear of it only when no manager can be reached. A chat that goes on failing is told once, until a turn in it ends well; a turn of your own that fails is always told.

When every Codex account is out of usage, you get one push, "Codex is out of usage", with the time an account is free again, and none for each chat that waits. When one has room again you get "Codex works again" if a message of yours had waited. A message that FEMME could not send again after the limit is told as "failed".

A chat you are writing in does not ring your phone: you sent it a message within the last five minutes, and the app you sent it with still has that chat in front of you. Its "finished" is then not sent. Its "asks you" waits: it goes out when you do not answer within five minutes, and earlier when you leave: at once when you open another chat or close the app, and after 30 seconds when the window is no longer in front of you. Your next message in the chat is the answer, and nothing is sent. The desktop app counts as in front of you while its window has the focus and you pressed a key, clicked, scrolled or moved the mouse in it within the last two minutes. The phone app does while it is open and the chat is the page you see. "needs you" is always sent at once. An app that does not say what it shows (a desktop or phone app from before this) changes nothing: the push goes out. A restart of FEMME sends the questions that waited.

When a question cannot be delivered (no network, ntfy is slow or down), FEMME tries four more times over about eight minutes, and stops as soon as you answer, mute the session or remove the phone. It first looks whether ntfy has the push after all, so you do not get it twice. When ntfy says the day is used up it does not try again. A failed "finished" is not repeated.

Known limits:

- Of a manager's "finished" within an hour only the first is sent, so a later report without `DONE:` is only in the chat.
- The hour counts from that first one, also when your phone was in quiet hours or the day's messages were nearly used up.
- While the router is down, a question without a question mark or a list is taken for "finished": from a manager it may then be silent within the hour, and from a worker it is not sent.
- A worker that wrote to its manager and asked you something else in the same turn is not pushed; the question is in its chat.
- `/effort xhigh`, `/compact` and another `/effort` that you typed right after each other in a chat before this version are taken for FEMME's own after a restart.
- When a compaction cut a manager's answer to you while its team worked on a round, the rest of the answer is filed with the round. It is in the chat all the same.
- A restart of the daemon forgets the tries that are left.
- Now and then a report is taken for a question ("let me know if anything looks off") and comes as "asks you", at the higher priority.
- When ntfy gives no clear answer and does not show its messages either, the push is not repeated: rather lost than sent twice.
- An ntfy server of your own that keeps no messages (its cache is off) can send one twice.

When fewer than 20 messages are left, the desktop's top bar and the phone app's home tab say so, with the time ntfy starts a new count. Until then look in FEMME for chats that wait for you.

To see what used up a day: every push is one line in the daemon's log, with its kind, the chat's id and to how many topics it went, never its text. `journalctl --user -u femmed -o cat | grep push` lists them.

## Claude's own pushes

Claude Code has a `PushNotification` tool ("Push when Claude decides" in `/config`): Claude tells your phone in its own words that a long task is done or that it needs a decision. Claude Code itself only delivers it through Remote Control to the Claude app, so FEMME sends it through ntfy instead: to `NTFY_TOPIC` and to every phone paired with the FEMME app that gets "needs you" pushes for that session (a muted session and quiet hours stay silent). The title is the session's label or its folder, and a tap opens the session.

- A FEMME chat: every `PushNotification` call is sent.
- A Claude in a terminal that FEMME mirrors: only when Claude Code answers that its own push was not sent for lack of Remote Control. When it held the push back because you are at that terminal, or you turned the setting off, FEMME sends nothing.

The chat shows the call as `🔔 push · <message>` with `sent to your phone`, or `not sent:` and the reason.

## A terminal on the phone (optional)

For when you want to watch or type into the agents yourself. [mosh](https://mosh.org) keeps the session through wifi/cellular switches and sleep, and echoes your typing before the server answers.

1. `MOSH=1` in `.env`, then `./laptop/sync.sh` (installs mosh on the server). On AWS, `./laptop/provision.sh` again opens UDP 60000-61000 in the security group; on your own server, open that range in its firewall.
2. Install **Moshi** (iOS) or **Blink Shell**. Generate a key in the app and copy the public key. On the laptop: `ssh <HOST> 'cat >> ~/.ssh/authorized_keys'`, paste, Ctrl-D.
3. Add the host in the app: `<your user>@<IP from .env>`, mosh on, command `herdr`.

SSH stays key-only; mosh starts over SSH and only then moves to UDP, so this opens nothing a key does not already open.

