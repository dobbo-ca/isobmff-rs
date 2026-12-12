# `chan` against the AAC channel order: design note

**Problem.** An `mp4a` entry can carry a QuickTime `chan` box (Apple's `AudioChannelLayout`). In a
QuickTime sound description of version 1 or 2, AVFoundation (macOS 26) reads `chan` as the order of
the decoded channels. In the version 0 entry that `CopiedTrack::read` writes, it ignores `chan` and
takes the order from the `esds` `channelConfiguration` (ISO/IEC 14496-3 1.6.3.5). When the two
orders differ, the copy plays the same audio on other speakers than the source does.

Seen with ffmpeg 5.1.3's MOV muxer and 5.1 AAC: `channelConfiguration` 6 (decoded C L R Ls Rs LFE),
and a `chan` with tag `UseChannelBitmap` and bitmap `0x3F`, which macOS reads as L R C LFE Ls Rs.
Read to the same explicit layout (`MPEG_5_1_D`), the source puts its centre channel on the left
speaker, and the copy puts it on the centre speaker. The copy is right by the AAC spec. But it does
not play as the source plays, so the copy is refused.

**Rule.** A `chan` whose channel order differs from the default order of the `esds`
`channelConfiguration` is `Unsupported("chan")`. A `chan` that agrees is copied unchanged. An entry
with no `chan` is unchanged.

## C1 Where

`CopiedTrack::read`, for every `mp4a` entry (version 0, 1 and 2), after the existing `mp4a` checks.
A version 0 entry is checked too: on Apple, a `qt  `-brand MOV with a version 0 entry can also be
read by its `chan`, and the copy is an ISO file where the `esds` gives the order.
Only a `chan` that is a direct child of the entry is read. A `chan` inside `wave` is already
`Unsupported("mp4a children")` (the `wave` child rule in `src/mp4a.rs`), and this rule does not
change that. More than one direct `chan` is `Unsupported("chan")`. The written entry keeps the
`chan`.

## C2 Reading `chan`

A full box, version 0, flags 0, then big endian: `mChannelLayoutTag` u32, `mChannelBitmap` u32,
`mNumberChannelDescriptions` n u32, then n descriptions of 20 bytes (`mChannelLabel` u32,
`mChannelFlags` u32, three `f32` coordinates). A version other than 0, or a size other than
24 + 20n, is `Malformed("chan")`.

The `chan` gives an ordered list of labels (CoreAudio `AudioChannelLabel` numbers):

- Tag 0 (`UseChannelDescriptions`): the `mChannelLabel` of each description, in order. A label 0
  (unused), 100 (use coordinates) or 0xFFFFFFFF (unknown) does not agree.
- Tag 0x00010000 (`UseChannelBitmap`): the set bits in ascending order, bit k as label k + 1 for
  bits 0 to 17. Any other bit does not agree. Since every AAC order of three or more channels starts
  with C (bit 2) and a bitmap puts L (bit 0) first, a bitmap agrees only as 0x4 (mono) or 0x3
  (stereo).
- Any other tag: the low 16 bits are the channel count. The tag agrees only if it is in this table
  with the listed order:

| Tag | Value | Order |
|---|---|---|
| `Mono` | 0x00640001 | C |
| `Stereo` | 0x00650002 | L R |
| `MPEG_3_0_B` (`AAC_3_0`) | 0x00720003 | C L R |
| `MPEG_4_0_B` (`AAC_4_0`) | 0x00740004 | C L R Cs |
| `MPEG_5_0_D` (`AAC_5_0`) | 0x00780005 | C L R Ls Rs |
| `MPEG_5_1_D` (`AAC_5_1`) | 0x007C0006 | C L R Ls Rs LFE |
| `AAC_6_1` | 0x008E0007 | C L R Ls Rs Cs LFE |
| `MPEG_7_1_B` (`AAC_7_1`) | 0x007F0008 | C Lc Rc L R Ls Rs LFE |

Every other tag, known or not, does not agree.

## C3 The `esds` order

`channelConfiguration` is read from the `AudioSpecificConfig` in the `DecoderSpecificInfo` of the
`esds`: `audioObjectType` (5 bits; 31 escapes to 32 + 6 bits), `samplingFrequencyIndex` (4 bits;
0xF is followed by 24 bits), then `channelConfiguration` (4 bits). An `esds` that does not read to
it, when a `chan` is present, is `Unsupported("chan")`. The default orders (14496-3 Table 1.19,
CoreAudio labels C 3, L 1, R 2, LFE 4, Ls 5, Rs 6, Lc 7, Rc 8, Cs 9):

| `channelConfiguration` | Order |
|---|---|
| 1 | C (label 3 or `Mono` 42) |
| 2 | L R |
| 3 | C L R |
| 4 | C L R Cs |
| 5 | C L R Ls Rs |
| 6 | C L R Ls Rs LFE |
| 7 | C Lc Rc L R Ls Rs LFE |

`channelConfiguration` 0 (the order comes from a `program_config_element`), and 8 or above, with a
`chan` present, is `Unsupported("chan")`. How Apple labels the side and back pairs of a PCE is not
known, so agreement cannot be shown. A PCE reader can come when a real source needs it.

The `chan` agrees when its label list equals the default order, element by element, and the count
is the same.

## C4 Stated limits

- HE-AAC v2 (parametric stereo) signals `channelConfiguration` 1 and decodes to stereo. A `Stereo`
  `chan` on such a stream does not agree and is refused. That is the safe direction.
- Configuration 7 orders differ between sources (some list side and back pairs where Apple lists
  Lc Rc). The table follows Apple's `AAC_7_1` tag. A mismatch refuses, which is safe. A false
  match is also possible: if a source writes `AAC_7_1` but Apple plays its configuration 7 stream
  in another order, the copy is accepted and its speakers differ. No configuration 7 source is
  seen; a macOS fixture is needed before one is trusted.
- That macOS reads a bitmap in ascending bit order is seen in one case (0x3F), not documented. The
  rule accepts only 0x4 (one channel) and 0x3 (L R, the only plausible reading of two bits).

## C5 Tests

Byte-builder tests in `tests/movie_write.rs`:

- agrees and is copied: no `chan`; `Stereo` tag with configuration 2; `MPEG_5_1_D` with 6;
  bitmap 0x3 with 2; descriptions [3, 1, 2, 5, 6, 4] with 6; HE-AAC with explicit SBR signalling
  (`AudioSpecificConfig` bits: `audioObjectType` 5, `samplingFrequencyIndex` 6, `channelConfiguration`
  2, then the extension fields `extensionSamplingFrequencyIndex` 3 and `audioObjectType` 2) with a
  `Stereo` `chan`, which shows that `channelConfiguration` is read at bit 9, before the extension
  fields (the same bytes with a `Mono` `chan` are refused).
- refused, `Unsupported("chan")`: bitmap 0x3F with 6 (the ffmpeg case); `MPEG_5_1_A` with 6;
  `Stereo` with 6 (count); descriptions [1, 2, 3, 4, 5, 6] with 6; a description label 0; an
  unknown tag; configuration 0 with a `chan`; two direct `chan`; a `chan` with an `esds` that does
  not read.
- `Malformed("chan")`: version 1; a size of 24 + 20n + 1.
- refused, `Unsupported("mp4a children")` as today: a `chan` inside `wave` (version 1 entry).

The 5.1 CI fixtures of the callers (version 1 and 2 entries with ffmpeg's bitmap) become refusal
fixtures. The stereo fixtures, whose bitmap is 0x3, still copy.

## C6 Callers

A caller maps `Unsupported("chan")` to its own audio error. A gate that checks copies refuses the
same sources by the same rule.
