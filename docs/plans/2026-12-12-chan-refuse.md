# Refuse a chan that disagrees with the AAC channel order: plan

Implements `docs/plans/2026-12-11-chan-order.md` (C1 to C6).

## Files

- `src/mp4a.rs`: the check, called from `written` for every `mp4a` version, after the existing
  checks (version 0: after `no_wave`; version 1 and 2: after the format fields).
- `tests/movie_write.rs`: the tests below.
- `docs/fmp4-writer.md`: one paragraph with the `chan` rule.

## Functions (all private to `src/mp4a.rs`)

- `const CHAN: Error = Error::Unsupported("chan")`
- `fn chan(children: &[u8], esds: Option<&[u8]>) -> Result<(), Error>`: finds the direct `chan`
  (a second one is `CHAN`), checks version 0 and size 24 + 20n (`Malformed("chan")`), reads the
  order of the `esds`, then `agrees`. With no `esds` given (version 0) the one direct `esds`.
- `fn agrees(b: &[u8], order: &[u32]) -> bool`: tag 0 (descriptions), `UseChannelBitmap` (bits 0
  to 17, ascending), other tags through `tag_order`.
- `fn tag_order(tag: u32) -> Option<&'static [u32]>`, `fn config_order(config: u32) ->
  Option<&'static [u32]>`: the tables of C2 and C3.
- `fn asc(b: &[u8]) -> Option<&[u8]>` (split out of `object_type`),
  `fn channel_config(asc: &[u8]) -> Option<u32>`, `fn bits(b, at, n) -> Option<u32>`.

No allocation, no panic path; arithmetic is checked or saturating.

## Tests (`tests/movie_write.rs`)

- `chan_agrees_and_is_copied`: no `chan`; `Stereo` with 2; `MPEG_5_1_D` with 6; bitmap 0x3 with 2;
  bitmap 0x4 with 1; descriptions [3, 1, 2, 5, 6, 4] with 6; description [42] with 1; HE-AAC with
  explicit SBR signalling and a `Stereo` `chan` (and the same bytes with `Mono`, refused). The
  entry is unchanged, with the `chan` before or after the `esds`.
- `chan_refused`: bitmap 0x3F with 6; `MPEG_5_1_A` with 6; `Stereo` with 6; descriptions
  [1, 2, 3, 4, 5, 6]; a label 0, 100 and 0xFFFFFFFF; an unknown tag; a bitmap bit past 17;
  configuration 0 and 8; two direct `chan`; an `esds` that does not read; no `esds`; two `esds`.
- `chan_malformed`: version 1; size 24 + 20n + 1; size 24 + 20n - 1.
- `chan_in_wave_refused`: `Unsupported("mp4a children")` for a version 1 entry.
- `src/mp4a.rs` unit test `versions_1_and_2_rewritten`: its `chan` is now a `Stereo` `chan`.
