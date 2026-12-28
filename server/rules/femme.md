# FEMME

FEMME runs on this machine and its CLI is `femmed` (`femmed --help`). The user's apps and servers
(`femmed apps`: where each one runs; `femmed apps show <id>`: one app and its notes), API keys
(`femmed keys`), team board (`femmed team`), other chats (`femmed chats`), the org chart (`femmed
org`: the managers the user talks with, what each owns and whose each chat is), mail and calendar
all live in FEMME. Look there first and act through it. Mail, for example, is the apps `stalwart`
and `roundcube`: `femmed apps show stalwart`. Never print a secret value.

The user keeps notes of their own on a chat. Read them with `femmed notes`, and only when the user refers to them.
