# Meetings

One click on **Record** in the top bar records a meeting; one click on **Stop** ends it. A chat
about the meeting then opens by itself, with a report (summary, decisions, who does what), and
answers questions about it. Nothing is recorded without the click, and FEMME shows a red
`● Recording 0:12:34` for as long as it records. There are no live subtitles. FEMME does not tell the
other people that they are recorded: that is yours to do.

**In a call and not recording, FEMME asks.** Join a call in Google Meet or in Teams in the browser and a
card in the middle of the screen says "Record this meeting?", above your other apps and also while the
call's tab is hidden. **Record** starts the recording, **Dismiss** ends the question. It never records by
itself, makes no sound and does not take the keyboard: no key presses its buttons, only the mouse. It
comes once per call. Unanswered it goes away after a minute, and it goes when the call ends. It stays away while
you record, while you wait to be let in and while you share your screen in a call. It needs the add-on
0.3.0 (below) and FEMME running; on Linux it needs a desktop with layer-shell (Hyprland, Sway, KDE) or
X11, elsewhere it does not come. For Zoom and the other apps it does not come either: use Record in the top bar.

**Nothing leaves your computer before you agree.** When a recording stops, FEMME asks whether to send
its sound to OpenAI for the transcript: "Always", "Only this one" or "Not this one". Without an answer
nothing is sent, also after a restart, and after "Not this one" there is no transcript and no report.
"Always" also covers what is still waiting; "Send meetings to OpenAI" in the `femme` menu turns it on
and off. The names of the people in the call go with the sound, so that they are written right.

The chats are under "Meetings" in the sidebar, named by day and time (`25 Dec 11:57`); the topic is
added once the report is written.
A desktop notification says when recording starts and stops, when the report is ready, and when something
is wrong during the call (a dead microphone, no sound from the others, no names).

## What happens

1. **On your computer** (`desktop/src/meeting/rec.rs`): your microphone and the computer's sound are
   recorded as separate tracks with `pw-record`, 16 kHz mono, into
   `~/.local/share/femme/meetings/<id>/`. It records all sound the computer plays, not only the call.
   A third track is the microphone without what the speakers play (PipeWire's echo canceller), so
   that on speakers the others' words are not taken for yours. It is the one that is transcribed;
   without it the raw microphone is, and lines that repeat what someone else just said are left out.
2. **Who spoke** (`names.rs`): the add-on (`browser/meet`) says which participant is heard
   when, in Google Meet and, not yet proven in a real call, in Teams in the browser (below). Where it cannot say, or there is no add-on, the line says `unknown`: never a guess. Another
   source of names only has to fill `names.jsonl` its own way.
3. **Cutting** (`cut.rs`): each stretch of speech of one speaker is one piece, at most 25 s.
4. **Transcribing**: the pieces go through the daemon (`POST /api/meetings/stt`, it has the
   `OPENAI_API_KEY`) to OpenAI's `gpt-transcribe`: with "Always" while the meeting goes on, else once you agreed. The box
   does not keep them.
5. **The report**: `POST /api/meetings` stores the transcript on the box
   (`<state>/meetings/<id>/`) and opens the chat there. The recording itself stays on your computer.

**Whether you are in a call** (`ask.rs`): the add-on tells FEMME, on this computer only, a random id for the
call, whether it is on, and whether you share your screen in it. No title, name, address or sound; the
names above are handed over only while FEMME records.

## What can go wrong

- **FEMME or the computer stops**: what was recorded is on disk to within a fraction of a second.
  At the next start FEMME asks whether to go on recording or to write the report. What was said while
  it was closed is not recorded.
- **Google Meet gives a voice number to another person** and says so late: what was said on it in the
  last minute becomes `unknown`, also after the fact. Were Meet more than a minute late, lines of
  the new person could keep the old name. This is the one known way to a wrong name.
- **More than three people talk at once**: Meet passes on about three voices at a time, so a fourth is
  not heard, and not recorded.
- **Teams in the browser** (`teams.js`) works by what other open-source recorders found in its page. When the
  page is not like that, FEMME says during the call that Teams cannot be read, `names.jsonl` keeps why
  (`health.blind`), and everybody is `unknown`. A voice number that goes to somebody else follows the same
  60 s rule as in Meet. In the first real call no voice number came at all, so everybody was `unknown`; from
  the add-on 0.4.0 on every connection of the page is watched, which has not been seen in a real call yet.
  Teams also says who is loudest, one person at a time and seconds late. The add-on keeps that in
  `names.jsonl` (`loud`, beside `sound`: when the call itself was heard), but it names nobody: a wrong name is
  worse than none, and how late it can be is not known yet.
- **The Teams and Zoom apps, Zoom in the browser and everything else** are recorded and written up the same
  way, but no names come from them: the others are `unknown`.
- **A headset is unplugged, or the device is changed**: both tracks go on with the system's new default
  device, and a gap of more than 0.2 s is put right in time. A track that gets no data for 3 s, or no
  microphone being left at all, is said within seconds.
- **A microphone that dies without being muted** (it sends pure silence after it was heard) is not
  noticed: some headsets do the same whenever their owner only listens.
- **The laptop sleeps**: recording goes on after it wakes; the gap is said in the chat.
- **No connection, or the transcriber's limit**: the pieces wait and go on by themselves, also after a restart.
- **A piece the transcriber refuses three times** is marked in the transcript; its sound is in the recording.

The sound takes about 115 MB an hour a track, three tracks. FEMME never deletes it.
- **The question "Record this meeting?"** can come while you share your screen from another program than the
  call's tab, and the others then see it. It can also stay for up to 75 s after the browser crashed in a call (closing the tab ends it at once).

## Why pieces, and why this model

Measured on synthetic Turkish and English speech, 72 words with switches inside sentences (2026-12-25,
word errors): `gpt-transcribe` 1, `gpt-4o-mini-transcribe` 1 to 3, `whisper-large-v3` 4 to 5,
`whisper-1` 34 (it leaves out one of the languages). `gpt-transcribe` also said nothing over noise. It costs
$0.0045 a minute. No language is named: with one fixed, Whisper translated or invented the other
(14 and 25 errors). A whole track sent at once to Whisper lost lines and got a sentence nobody said over
silence; that is why speech is cut into pieces, which also gives each line its speaker and time.

## Testing

`FEMME_MEETING_SINKS=<mic sink>,<sound sink>` records the monitors of two PipeWire sinks instead of the
microphone and the speakers; use null sinks and synthetic voices. `node browser/meet/decode.test.mjs`
tests the add-on's reading of Meet's messages, `hook.test.mjs` and `teams.test.mjs` a pretend call each, `call.test.mjs` when a call counts as on.
`update.test.mjs` tests when it takes over a newer version of itself.
`sh laptop/test/addon-install.sh` tests how a release puts it in place.

**The add-on** is loaded once from `~/.local/share/femme/addon`: on Chromium's extensions page, with developer mode
on and left on, "Load unpacked", Documents, `FEMME-addon`. That is a link to the folder, because the window hides
`~/.local`; it is made anew with a release, and only needed for loading. Remove an add-on loaded from anywhere
else, two would both report the call. Only a release
writes that folder: the desktop updater copies the add-on of the released commit beside it, with a list of
checksums (`released.json`), and swaps it in whole (`laptop/addon-install.sh`). Every 5 minutes, and when
Chromium starts, the add-on looks there, and reloads itself when the version is higher than its own and every
file matches the list, not while a Meet or Teams page is open. A change to it needs a higher version in
`manifest.json`, and so does taking one back: neither the folder nor the add-on goes to an older version.
Loaded from a checkout, for work on it, it never updates itself.
