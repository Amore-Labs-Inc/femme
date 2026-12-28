# Rules for agents working in this repo

Each rule names the check that enforces it. More than one session works in this checkout at
once, so most of these exist to keep sessions from breaking each other.

1. **Test the crate you touched.** Daemon and libraries: `cargo test -p <crate>` from the root.
   Desktop: `cargo test --lib --bins` in `desktop/` (its own workspace). Phone: `flutter test` in
   `mobile/app`. `cargo clippy -p <crate> --all-targets` is clean before a push.
2. **Format single files only:** `rustfmt --edition 2021 <file>`. Never `cargo fmt` over the
   tree: it rewrites files other sessions are editing.
3. **Stage your own paths.** Never `git add -A`. Uncommitted edits you did not make belong to
   another session: do not stash, reset or commit them.
4. **Small commits, one unit each.** Push only what is finished and verified (`main` deploys
   itself: `server/deploy.sh` on a timer).
5. **Never stop or restart the live `femmed.service`.** A pushed commit is how the daemon changes.
6. **The wire stays compatible.** A new request variant drops the connection against any daemon
   older than the app. Reuse an existing request (see D2 in `docs/00_STATE.md`) or gate it.
7. **No secrets or personal data** in code, tests, docs or commits. CI runs gitleaks
   (`.github/workflows/ci.yml`, job `secrets`).
8. **Fail closed on unknowns.** A value only the owner knows (a threshold on their hardware, a
   product choice, an approval) is marked `awaiting-human` in `docs/00_STATE.md`, never invented.
9. **The owner's webcam and screen need a yes each time.** Eye care is tested on a recorded clip
   (`FEMME_BLINK_SOURCE`) until they say otherwise.
10. **Behaviour the user sees is documented in the same push** (`docs/desktop-ui.md`,
    `docs/usage.md`, `docs/router.md`).
