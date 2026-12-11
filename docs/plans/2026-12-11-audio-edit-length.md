# Audio edit length and audio track boxes

**Goal:** A copied AAC track ends where the source's edit ends, and no box of an audio track is
dropped or moved without an error.

**Before this change:** the copy's audio edit had `segment_duration` 0 (to the end of the media).
A source whose edit ends before its media (an end trim: phone files have one) gave a copy that
played the trimmed samples. A box of an audio track that the copy does not write, or that is in
another place (`elng` or `udta` under `mdia`), was dropped with no error.

## Rules

1. The rule of the `meta` and `tmcd` tracks holds for audio: with `seg` the source edit's
   `segment_duration` and `E` the source empty edit, the copy's edit is `seg + E` (a `seg` of 0
   stays 0). Media that ends at least one movie tick before the edit is `Unsupported("edit list")`.
   `docs/fmp4-writer.md`, Copied tracks.
2. The box list with parents holds for audio, with `smhd` as the media header (at most one; the
   copy writes its own, with the source balance). The padding boxes `free`, `skip` and `wide` are
   dropped at any level. Anything else is `Unsupported("track box")`.

Cost: `CopiedTrack::read` walks the sample table of an audio track once (it read one sample).

## Tests

- `audio_edit_keeps_length`: media of 1950.5 movie ticks under an edit of 1920, 1951 (rounded up),
  1952 (refused) and 0.
- `audio_track_boxes`: every listed box in place; each kind of refusal; padding. `audio_balance_copied`.
- `aac_round_trip`: an empty edit plus an edit.
- Parity gate 8e: a source with AAC priming made by ffmpeg, next to the corpus mixes. `-copyts`,
  because ffmpeg starts a fragmented file at its priming and moves every time by it.
