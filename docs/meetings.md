# Meetings

One click on **Record** in the top bar records a meeting; one click on **Stop** ends it. A chat
about the meeting then opens by itself, with a report (summary, decisions, who does what), and
answers questions about it. Nothing is recorded without the click, and FEMME shows a red
`● Recording 0:12:34` for as long as it records. There are no live subtitles. FEMME does not tell the
other people that they are recorded: that is yours to do.

## What happens

1. **On your computer** (`desktop/src/meeting/rec.rs`): your microphone and the computer's sound are
   recorded as separate tracks with `pw-record`, 16 kHz mono, into
   `~/.local/share/femme/meetings/<id>/`. It records all sound the computer plays, not only the call.
   A third track is the microphone without what the speakers play (PipeWire's echo canceller), so
   that on speakers the others' words are not taken for yours. It is the one that is transcribed;
   without it the raw microphone is, and lines that repeat what someone else just said are left out.
2. **Who spoke** (`names.rs`): the Meet add-on (`browser/meet`) says which participant is heard
   when. Where it cannot say, or there is no add-on, the line says `unknown`: never a guess. Another
   source of names only has to fill `names.jsonl` its own way.
3. **Cutting** (`cut.rs`): each stretch of speech of one speaker is one piece, at most 25 s.
4. **Transcribing**: the pieces go through the daemon (`POST /api/meetings/stt`, it has the
   `GROQ_API_KEY`) to Groq's `whisper-large-v3` while the meeting goes on. The box does not keep them.
5. **The report**: `POST /api/meetings` stores the transcript on the box
   (`<state>/meetings/<id>/`) and opens the chat there. The sound stays on your computer.

## What can go wrong

- **FEMME or the computer stops**: what was recorded is on disk to within a fraction of a second.
  At the next start FEMME asks whether to go on recording or to write the report. What was said while
  it was closed is not recorded.
- **Google Meet gives a voice number to another person** and says so late: what was said on it in the
  last minute becomes `unknown`, also after the fact. Were Meet more than a minute late, lines of
  the new person could keep the old name. This is the one known way to a wrong name.
- **More than three people talk at once**: Meet passes on about three voices at a time, so a fourth is
  not heard, and not recorded.
- **Teams, Zoom and everything else** are recorded and written up the same way, but no names come from
  them: the others are `unknown`.
- **The laptop sleeps**: recording goes on after it wakes; the gap is said in the chat.
- **No connection, or Groq's limit**: the pieces wait and go on by themselves, also after a restart.
  The free plan takes 10 requests a minute and little sound an hour, so a long meeting's report comes late there.
- **A piece Groq refuses three times** is marked in the transcript; its sound is in the recording.

The sound takes about 115 MB an hour a track, three tracks. FEMME never deletes it.

## Why pieces, and why no fixed language

Measured on synthetic Turkish and English speech. A whole track sent at once lost lines, came back
translated, and had a sentence nobody said over a silence. Per piece, with the language left to the
model, 72 words with switches inside sentences had 5 errors; with Turkish fixed 14, with English fixed 25
(the model translates or invents). The hint says that both languages are spoken and names the people.

## Testing

`FEMME_MEETING_SINKS=<mic sink>,<sound sink>` records the monitors of two PipeWire sinks instead of the
microphone and the speakers; use null sinks and synthetic voices. `node browser/meet/decode.test.mjs`
tests the add-on's reading of Meet's messages.
