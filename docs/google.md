# Mail and calendar

The desktop app's Mail and Calendar panels read and change your Google mail and calendars
through the daemon (`Req::Google`, `crates/femmed/src/google.rs`). Several Google accounts can
be signed in at once. Mail is shown one account at a time. Calendar shows every account's
events together, and a meeting that appears on two of your calendars is shown once.

## The Google app (once)

FEMME signs in through a Google app of your own:

1. In console.cloud.google.com, make a project (FEMME) and enable the **Gmail API** and the
   **Google Calendar API**.
2. Set up the OAuth consent screen:
   - Choose **External**, so that Gmail and Workspace accounts can all sign in.
   - Add each of your addresses as a test user.
   - Press **Publish app**. An app left in "Testing" loses its sign-ins every 7 days.
   - Google warns that the app is unverified when you sign in; continue past it.
3. Create an OAuth client ID of type **Desktop app**.
4. Paste its ID and secret into the Mail or Calendar panel and press **Save and sign in**. The
   panel shows these steps and a link to the console while the app is not set up. Both values go
   to the key vault as `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` (`Req::Keys`), and the sign-in
   starts. From a terminal on the box, `femmed keys add GOOGLE_CLIENT_ID` (value on stdin) does the
   same.

## Signing in

Press **Sign in with Google** (or **Add account**) in either panel. The app opens Google's page
in your browser and waits on a `127.0.0.1` port for the browser to come back. The daemon then
exchanges the code (with PKCE) and stores the account's refresh token in the key vault as
`GOOGLE_REFRESH_<ADDRESS>`. Signing out an account deletes its refresh token. To revoke FEMME's
access completely, remove it in your Google account under Security → Third-party access.

Scopes: `gmail.modify` (read, label, archive, trash, send; never delete for good) and `calendar`.

## What it can do

- **Mail:** the newest mails of a Gmail search (the inbox by default), one mail as text,
  archive, read/unread, star, trash, send, and reply in the same thread.
- **Calendar:** the events of every calendar shown in Google Calendar, and Yes/No/Maybe on an
  invitation (the organiser is notified).
