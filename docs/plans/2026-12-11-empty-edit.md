# A source lead as an empty edit in the copy

**Goal:** a copied track whose source starts late (an empty edit before its media) plays at the
same time as in the source on AVFoundation, Chrome and Firefox.

**Before this change:** the copy had no empty edit. The lead `E` (movie timescale) was added to
every decode time as `E' = (2*E*ts + mvhd_ts) / (2*mvhd_ts)`, and the edit after it became
`seg + E`. AVFoundation ignores a `tfdt` that starts above 0 in a fragmented file: it played the
audio of such a copy at 0, 500 ms early for a 500 ms lead (video likewise).

**Proof:** vidcopy-rs #22, run 48889965741, copies patched by hand to the shape below. AVFoundation
(macOS 26), ffprobe, Chrome 159 and Firefox 162 progressive play an audio lead and a video lead in
sync (within 40 ms; AVFoundation within one tick). Chrome MSE before 159 ignores both edit entries:
the copies are for progressive playback.

## Rules

1. A source `[(E, -1), (seg, m)]` with `E > 0` gives the copy `[(E, -1), (seg, m + S)]` when
   `m + S` is 0 (else rule 5), rate 1 on both, for video (`copy_edits`) and for every copied track
   (`track_edit`, where `S` is 0). The media is not shifted: `EditCopy::shift` is `S`, and a copied
   track's first `tfdt` is its first source decode time. An empty edit with `E` = 0 is no lead and
   is not written.
2. The edit after the empty edit keeps the source `seg`. A `seg` of 0 stays 0.
3. `tkhd` is the sum of the written edits (`track_duration`, unchanged): `E + seg`, and with `seg` 0
   `E` plus the media from `m` to its end, rounded up. That can differ from the old value (the old
   lead was rounded to whole media ticks); `mvhd` and `mehd` follow, by their unchanged rules.
4. `sidx` EPT: `max(0, cts - m) + E'_v` with `E'_v` half up (`earliest`; it was a floor). With rule
   1 the value is the old one.
5. `E > 0` before an edit with `m > 0` stays `Unsupported("timing: empty edit with media_time")`.
   The test is now `E > 0` (it was `E' > 0`): the copy would carry this shape, and the proof could
   not show it in sync on Firefox (a lead before a priming `media_time`). A video copy with `S > 0`
   would write `[(E, -1), (seg, S)]`, a lead before a `media_time` above 0 too, so it is refused
   with the same error. With no source empty edit, `S > 0` is unchanged. For `av01` the decode
   delay is 0, so `S` is 0 whenever the first time is 0 or more.
6. `mvhd` timescale 0 stays `Unsupported("timing")`.

`CopiedTrack` holds its edits as a `Vec<Edit>` (at most two); `audio_trak` writes them all. `edts`
already writes any count and picks the version.

## Tests

- `copy_edits_vectors`: the vector of `docs/fmp4-writer.md`, `[empty(26), edit(100, 0)]` at ts 600,
  mvhd 1000, delta 20, is refused at p0 10 (`S` = 10); at p0 20, p_end 70 (`S` = 0) it gives shift
  0, edits `[(26, -1), (100, 0)]`, dts 0, 10, 20, 30, 40, cts 20, 60, 40, 30, 50. At p0 -5, delta 0
  (`S` = 5) the lead is refused and `[edit(100, 0)]` gives `[(100, 5)]`. `[empty(7), edit(50, 0)]`:
  shift 0, `[(7, -1), (50, 0)]`; with `seg` 0, `[(7, -1), (0, 0)]`. `[empty(0), edit(50, 5)]`:
  `[(50, 15)]`. The old `E'` vectors (15, 1) move to `earliest`.
- `earliest_presentation_time`: 1 movie tick at 1000 on ts 600 is now 1 (half up of 0.6); 25 gives
  15; 5 at ts 100 gives 1 (half up).
- `audio_edits`, `track_edit_lengths`: two edits and no lead; `[edit(1, -1), edit(0, 1024)]` at ts 1
  is now the `media_time` refusal (rule 5); the overflow vectors of `seg + E` and of the lead go.
- `aac_round_trip`: the copy's audio edits equal the source's `[(100, -1), (118, 0)]`, `mvhd` and
  `mehd` 218, every audio `dts` equal to the source's. `aac_traf_layout`: the audio `tfdt` without
  the lead. `empty_edit_added`: edits `[(100, -1), (1200, 0)]`, `tkhd` 1300, first `dts` 0.
- New: a video copy with a lead through the writer (`elst` `[(26, -1), (100, 0)]`, `tkhd` 126,
  `sidx` EPT 16).
- `durations_and_versions`: the comment of the `sidx` EPT 4 says half up (4.2).

`docs/fmp4-writer.md` (edit list of a shifted copy, copied tracks' edit, refusal table, `sidx`,
tests) and the doc comments of `copy_edits`, `EditCopy`, `track_edit` and `CopiedTrack::read`
change with the code.
