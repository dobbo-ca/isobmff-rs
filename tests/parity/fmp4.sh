#!/bin/sh
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# Fragmented MP4 writer oracle of isobmff-rs (docs/parity.md, "Fragmented MP4 writer"). CI only,
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# called by .github/ci/Dockerfile (stage `fmp4`) from the repo root:
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#   fmp4.sh <report-dir>     every corpus file with an `av01` track that examples/fmp4w.rs can
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            represent is rewritten with isobmff::MovieWriter; ffprobe must read the
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            same packets from the source and the rewrap, without errors, ffmpeg must
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            decode both to the same frames, and the rewraps go through gate 5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            (isobmff-oracle mp4 against ffprobe); a rewrap with audio (the
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            `soun` tracks copied by fmp4w) must give the same audio packets
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            (ffmpeg -c copy -f framemd5) as the source; each av01 .mp4 is also
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            muxed with a corpus AAC track (stream copy) so that this runs; a
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            synthetic source (rawsrc, examples/rawbox.rs) with uuid, moov/udta,
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            moov/meta, trak/udta and trak/tapt must keep them in its rewrap byte for
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            byte, with the same ffprobe tags (gate 8f); an MP4 with a
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            time code track made by ffmpeg must keep its tmcd packets and
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            video timecode tag (8g) and the hdlr box of every track (8h); the report
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            is summary.md and fmp4.diff; the caller writes `status` (0 only when
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
#                            every gate passed)
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# Binaries on PATH: fmp4w (examples/fmp4w.rs), rawbox (examples/rawbox.rs), isobmff-oracle
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# (examples/oracle.rs), ffprobe, ffmpeg and gawk. The corpus is the BuildKit cache mount of fetch.sh at /data, as in run.sh.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# Environment: FMP4_MIN_EQUAL (default 3): the least number of files whose decoded frames are
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# compared and equal, so a decoder that did not work fails the gate instead of passing it empty;
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# FMP4_MIN_AUDIO (default 1): the least number of rewraps whose audio packets are compared.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
set -u
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
export LC_ALL=C
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
W=/work-fmp4
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
D=${DATA:-/data}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
LIST=${DATA_LIST:-/data.list}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
MIN=${FMP4_MIN_EQUAL:-3}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tab=$(printf '\t')
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# gate <label> <diff-file>: an empty or missing diff passes.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
gate() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  lines=$(cat "$2" 2>/dev/null | wc -l); lines=$((lines + 0))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  if [ "$lines" -eq 0 ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| $1 | ok |" >> "$REP/summary.md"; rm -f "$2"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  else
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| $1 | FAIL, $lines diff lines |" >> "$REP/summary.md"; bad=1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# Every corpus file: "name<TAB>path", name = path under the source with / as __.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
corpus() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  while IFS=$tab read -r name key; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    find "$D/v/$key/$name" -type f | while IFS= read -r f; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      n=$(printf '%s' "${f#"$D/v/$key/"}" | sed 's#/#__#g')
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      printf '%s\t%s\n' "$n" "$f"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    done
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done < "$LIST" | sort
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# packets <file> <tmp> <id>: the `s` and `at` lines of ffprobe-tracks.sh for track <id>, with the
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# byte position (field 4 of `s`) blanked: the rewrap moves every sample.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
packets() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  sh tests/parity/ffprobe-tracks.sh "$1" "$2" |
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    awk -v id="$3" '($1 == "s" || $1 == "at") && $2 == id { if ($1 == "s") $4 = "-"; print }'
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# mixes: the corpus has no av01 MP4 with audio, so every av01 .mp4 of $W/files is muxed (stream
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# copy, no encoder) with the first AAC track of a corpus .mp4; ffmpeg's mov muxer writes the AAC
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# edit list and `roll` sample group. Prints "mix__name<TAB>path" per mixed file.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
mixes() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mkdir -p $W/mix; : > $W/av1; aac=
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  while IFS=$tab read -r n f; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    case $f in *.mp4) ;; *) continue ;; esac
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    c=" $(ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$f" 2> /dev/null | tr '\n' ' ')"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    case $c in *" av1 "*) printf '%s\t%s\n' "$n" "$f" >> $W/av1 ;; esac
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ -z "$aac" ]; then case $c in *" aac "*) aac=$f ;; esac; fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done < $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ -n "$aac" ] || return 0
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  while IFS=$tab read -r n f; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ffmpeg -nostdin -v error -i "$f" -i "$aac" -map 0:v:0 -map 1:a:0 -c copy -shortest "$W/mix/$n" 2> /dev/null &&
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      printf 'mix__%s\t%s\n' "$n" "$W/mix/$n"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done < $W/av1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# rawsrc: the synthetic source of gate 8f, from the first av01 .mp4 of $W/av1 that works: its video
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# stream copied by ffmpeg with format tags (moov/udta), then `rawbox insert` adds a top-level uuid,
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# a moov/meta, a trak/udta and a trak/tapt; fmp4w must rewrap it. Prints "raw__synthetic.mp4<TAB>path".
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
rawsrc() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mkdir -p $W/raw
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  while IFS=$tab read -r n f; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ffmpeg -nostdin -v error -y -i "$f" -map 0:v:0 -c copy -metadata title='fmp4w raw source' \
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      -metadata comment=synthetic $W/raw/a.mp4 2>> $W/raw/log &&
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      rawbox insert $W/raw/a.mp4 $W/raw/synthetic.mp4 2>> $W/raw/log &&
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      fmp4w $W/raw/synthetic.mp4 $W/raw/probe.mp4 >> $W/raw/log 2>&1 &&
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      { printf 'raw__synthetic.mp4\t%s\n' "$W/raw/synthetic.mp4"; return 0; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done < $W/av1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# tags <file>: the stream and format tags of ffprobe, without the ftyp ones (the copy writes its own)
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# and the stream `encoder` (ffmpeg's name for the compressorname, "AOM Coding" in the copy's av01).
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tags() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffprobe -v error -show_entries stream_tags:format_tags "$1" 2>&1 |
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    grep -v -e '^TAG:major_brand=' -e '^TAG:minor_version=' -e '^TAG:compatible_brands=' |
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    gawk '/^\[STREAM\]/ { s = 1 } /^\[\/STREAM\]/ { s = 0 } !(s && /^TAG:encoder=/)'
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# rawcheck <source> <copy>: gate 8f. Every udta, meta and uuid box of the source (rawbox dump) is in
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# the copy byte for byte, the tapt children have the same sizes, and ffprobe reads the same tags.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
rawcheck() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  rawbox dump "$1" $W/raw/a && rawbox dump "$2" $W/raw/b || { echo "rawbox dump failed"; return; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  for k in top.uuid.0 moov.udta.0 moov.meta.0 trak1.udta.0 trak1.tapt; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ -f $W/raw/a/$k ] || echo "the synthetic source has no $k"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  diff -r $W/raw/a $W/raw/b
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  tags "$1" > $W/raw/a.tags; tags "$2" > $W/raw/b.tags
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  grep -q '^TAG:title=fmp4w raw source$' $W/raw/a.tags || echo "ffprobe: the source has no title tag"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  grep -q '^TAG:com.example.synthetic=raw meta$' $W/raw/a.tags || echo "ffprobe: the source has no mdta tag"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  diff $W/raw/a.tags $W/raw/b.tags
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# aacsrc: an av01 and AAC file with priming made by ffmpeg (testsrc2, sine; its AAC encoder writes an
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# edit with media_time 1024), for gate 8e. Prints "aac__priming.mp4<TAB>path".
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
aacsrc() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mkdir -p $W/aac
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffmpeg -nostdin -v error -y -f lavfi -i testsrc2=s=320x180:r=25:d=2 -f lavfi -i sine=r=48000:d=2 \
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    -c:v libaom-av1 -cpu-used 8 -pix_fmt yuv420p -c:a aac $W/aac/src.mp4 2>> $W/aac/log &&
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    printf 'aac__priming.mp4\t%s\n' $W/aac/src.mp4
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# audiomd5 <file>: every audio packet with its times, size and hash. -copyts: ffmpeg starts a
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# fragmented file at its AAC priming and would move every time by it. Without the side data (only a
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# flat file gets the skip samples) and the duration of the last packet (ffmpeg gives the whole frame
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# in a fragmented file).
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
audiomd5() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffmpeg -nostdin -v error -copyts -i "$1" -map 0:a -c copy -f framemd5 - 2> /dev/null |
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    cut -d, -f1-6 | sed -E '$s/^(([^,]*,){3})[^,]*/\1 -/'
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# tcsrc: the time code source of gates 8g and 8h: a 2 s av01 file made by ffmpeg (testsrc2), then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# stream-copied into an MP4 with a time code (ffmpeg writes a `tmcd` track and the video `tref`). Not
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# a corpus file: ffprobe gave no timecode tag for the one made from the first mix. It is listed under
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# the name tc__timecode.mp4 (the rewrap's name). Prints "name<TAB>path".
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tcsrc() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mkdir -p $W/tc
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffmpeg -nostdin -v error -y -f lavfi -i testsrc2=s=320x180:r=25:d=2 \
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    -c:v libaom-av1 -cpu-used 8 -pix_fmt yuv420p $W/tc/src.mp4 2>> $W/tc/log || return 0
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffmpeg -nostdin -v error -y -i $W/tc/src.mp4 -map 0 -c copy -timecode 01:00:00:00 -f mp4 $W/tc/tc.mp4 \
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    2>> $W/tc/log && printf 'tc__timecode.mp4\t%s\n' $W/tc/tc.mp4
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# tcid <file>: the track id of the first `tmcd` stream (compact output: fields are key=value, id is
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# hex like 0x3).
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tcid() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  ffprobe -v error -show_entries stream=id,codec_tag_string -of compact=p=0 "$1" 2> /dev/null |
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    gawk -F'|' '/codec_tag_string=tmcd/ { for (i = 1; i <= NF; i++) if ($i ~ /^id=/) {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      sub(/^id=/, "", $i); print strtonum($i); exit } }'
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# tctag <file>: the `timecode` tag of every stream.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tctag() { ffprobe -v error -show_entries stream_tags=timecode "$1" 2>&1; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# tccheck <source> <rewrap>: gate 8g. ffprobe reads the same packets of the `tmcd` track (positions
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# blanked) and the same `timecode` stream tags from both; the source must have them.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
tccheck() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  id=$(tcid "$1")
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ -n "$id" ] || { echo "the time code source has no tmcd stream"; return; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ -f "$2" ] || { echo "fmp4w did not rewrap the time code source"; return; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  packets "$1" $W/t/a "$id" > $W/tc/a.txt
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  packets "$2" $W/t/b "$id" > $W/tc/b.txt
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ -s $W/tc/a.txt ] || echo "ffprobe: the source has no tmcd packets (track $id)"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  diff $W/tc/a.txt $W/tc/b.txt
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  tctag "$1" > $W/tc/a.tag; tctag "$2" > $W/tc/b.tag
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  grep -q '^TAG:timecode=01:00:00:00$' $W/tc/a.tag || echo "ffprobe: the source has no timecode tag"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  diff $W/tc/a.tag $W/tc/b.tag
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# hdlrcheck <source> <rewrap>: gate 8h. The whole hdlr box of every track (rawbox hdlr, by track id)
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
# is the same, and the source has a tmcd one.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
hdlrcheck() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  rawbox hdlr "$1" > $W/tc/a.hdlr && rawbox hdlr "$2" > $W/tc/b.hdlr || { echo "rawbox hdlr failed"; return; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  grep -q 746d6364 $W/tc/a.hdlr || echo "the time code source has no tmcd hdlr"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  diff $W/tc/a.hdlr $W/tc/b.hdlr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
full() {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  REP=$1 bad=0
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  rm -rf $W; mkdir -p "$REP" $W/out $W/m $W/t
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  corpus > $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mixes > $W/mixed; cat $W/mixed >> $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  rawsrc > $W/rawsrc; cat $W/rawsrc >> $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  aacsrc > $W/aacsrc; cat $W/aacsrc >> $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  tcsrc > $W/tcsrc; cat $W/tcsrc >> $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  total=0 rewrapped=0 equal=0 skipped=0 undecodable=0 audio=0 dropped=0 noraw=0
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  mixed=$(wc -l < $W/mixed); mixed=$((mixed + 0))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  MIN_AUDIO=${FMP4_MIN_AUDIO:-1}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  : > $W/d-fmp4w; : > $W/d-packets; : > $W/d-stderr; : > $W/d-decode; : > $W/d-diff; : > $W/d-gate5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  : > $W/d-audio; : > $W/d-tc; : > $W/d-hdlr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  : > $W/skip-reasons
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # The loop reads $W/files on stdin: every ffmpeg in it needs -nostdin, or ffmpeg reads the next
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # file names as key commands (it cut "raw_" from raw__synthetic.mp4 and can skip a file).
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  while IFS=$tab read -r n f; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    total=$((total + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    reason=$(fmp4w "$f" "$W/out/$n" 2> $W/err); rc=$?
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    case $rc in
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      0) ;;
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      10) skipped=$((skipped + 1)); echo "${reason#skip"$tab"}" >> $W/skip-reasons; continue ;;
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      *) echo "$n${tab}fmp4w failed: $(head -n 1 $W/err)" >> $W/d-fmp4w; rm -f "$W/out/$n"; continue ;;
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    esac
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    rewrapped=$((rewrapped + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ! grep -q '^raw not copied' $W/err || noraw=$((noraw + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    id=$(ffprobe -v error -show_entries stream=id -of csv=p=0 "$W/out/$n" 2> /dev/null | head -n 1)
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    id=$((${id:-0} + 0))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    # (a) the same packets, (b) no ffprobe error on the rewrap.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    packets "$f" $W/t/a "$id" > $W/a.txt
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    packets "$W/out/$n" $W/t/b "$id" > $W/b.txt
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ ! -s $W/b.txt ] || ! cmp -s $W/a.txt $W/b.txt; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      { echo "=== $n (track $id)"; diff $W/a.txt $W/b.txt | head -n 40; } >> $W/d-packets
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ "$(cat $W/t/b.rc)" != 0 ] || [ -s $W/t/b.err ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      { echo "=== $n"; head -n 10 $W/t/b.err; } >> $W/d-stderr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    # (e) the same audio packets (times, sizes, hashes), when the rewrap carries audio.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ -n "$(ffprobe -v error -select_streams a -show_entries stream=index -of csv=p=0 "$W/out/$n" 2> /dev/null)" ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      audio=$((audio + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      audiomd5 "$f" > $W/a.fmd5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      audiomd5 "$W/out/$n" > $W/b.fmd5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      if [ ! -s $W/b.fmd5 ] || ! cmp -s $W/a.fmd5 $W/b.fmd5; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
        { echo "=== $n (audio)"; diff $W/a.fmd5 $W/b.fmd5 | head -n 40; } >> $W/d-audio
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    elif grep -q '^audio not copied' $W/err; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      # fmp4w refused the soun tracks (CopiedTrack::read); a mixed file must keep its audio.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      dropped=$((dropped + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      case $n in mix__* | aac__*) echo "$n${tab}$(grep '^audio not copied' $W/err | head -n 1)" >> $W/d-audio ;; esac
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    # (c) the same decoded frames.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ffmpeg -nostdin -v error -i "$f" -map "0:i:$id" -f md5 - > $W/a.md5 2> /dev/null || {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      undecodable=$((undecodable + 1)); continue
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ffmpeg -nostdin -v error -i "$W/out/$n" -map "0:i:$id" -f md5 - > $W/b.md5 2> $W/err || {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      echo "$n${tab}the rewrap does not decode: $(head -n 1 $W/err)" >> $W/d-decode; continue
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if cmp -s $W/a.md5 $W/b.md5; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      equal=$((equal + 1))
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    else
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      echo "$n${tab}decoded frames differ" >> $W/d-diff
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done < $W/files
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # (d) gate 5 on the rewraps: the tracks of isobmff-rs against ffprobe.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  isobmff-oracle mp4 $W/out $W/m 2> $W/m.err || echo "isobmff-oracle mp4 failed" >> $W/d-gate5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  for p in $W/out/*; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ -f "$p" ] || continue
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    n=${p##*/}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    sh tests/parity/ffprobe-tracks.sh "$p" $W/t/g > $W/t/g.txt 2> /dev/null
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fe=0
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ "$(cat $W/t/g.rc 2> /dev/null)" = 0 ] || fe=1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ ! -s $W/t/g.err ] || fe=1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    gawk -M -v fferr=$fe -f tests/parity/mp4cmp.awk "$W/m/$n/tracks.txt" $W/t/g.txt > $W/d1 2>&1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ ! -s $W/d1 ] || { echo "=== $n"; head -n 40 $W/d1; } >> $W/d-gate5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # (f) the raw boxes and tapt of the synthetic source.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # The source is rewrapped here again, so the check does not depend on the loop's output name.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  if [ -s $W/rawsrc ] && fmp4w $W/raw/synthetic.mp4 $W/raw/copy.mp4 > /dev/null 2>> $W/raw/log; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    rawcheck $W/raw/synthetic.mp4 $W/raw/copy.mp4 > $W/d-raw 2>&1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  else
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    { echo "no synthetic raw-box source was built and rewrapped"; head -n 20 $W/raw/log 2> /dev/null; } > $W/d-raw
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  # (g) the tmcd packets and timecode tags, (h) the hdlr boxes, of the time code source.
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  if [ -s $W/tcsrc ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    tccheck $W/tc/tc.mp4 $W/out/tc__timecode.mp4 > $W/d-tc 2>&1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ -f $W/out/tc__timecode.mp4 ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      hdlrcheck $W/tc/tc.mp4 $W/out/tc__timecode.mp4 > $W/d-hdlr 2>&1
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    else
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      echo "fmp4w did not rewrap the time code source" > $W/d-hdlr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  else
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    { echo "no time code source was built"; head -n 20 $W/tc/log 2> /dev/null; } > $W/d-tc
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "no time code source was built" > $W/d-hdlr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ "$equal" -ge "$MIN" ] || echo "only $equal files compared and equal, want at least $MIN" > $W/d-cover
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  [ "$audio" -ge "$MIN_AUDIO" ] ||
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "only $audio rewraps with audio compared, want at least $MIN_AUDIO" >> $W/d-cover
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  {
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "## isobmff-rs fragmented MP4 writer: rewrap parity"; echo
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    ffprobe -version | head -n 1; echo
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| quantity | count |"; echo "|---|---|"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| corpus files | $total |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| skipped, no av01 track or not representable | $skipped |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| rewrapped | $rewrapped |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| av01 files muxed with an AAC track (mix__) | $mixed |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| rewrapped with audio, audio packets compared | $audio |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| rewrapped without their audio (CopiedTrack::read refused it) | $dropped |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| rewrapped without their udta/meta/uuid (a meta iloc at file offsets) | $noraw |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| source not decodable by ffmpeg, not compared | $undecodable |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo "| decoded frames equal | $equal |"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    if [ -s $W/skip-reasons ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      echo; echo "skipped files by reason:"; echo; echo "| reason | files |"; echo "|---|---|"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
      sort $W/skip-reasons | uniq -c | while read -r c r; do echo "| $r | $c |"; done
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    echo; echo "| gate | result |"; echo "|---|---|"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  } > "$REP/summary.md"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8 fmp4w wrote every file it did not skip" $W/d-fmp4w
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8a ffprobe packets of source and rewrap equal" $W/d-packets
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8b ffprobe reads the rewraps without errors" $W/d-stderr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8c ffmpeg decodes the rewraps" $W/d-decode
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8c decoded source equals decoded rewrap" $W/d-diff
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8d gate 5 on the rewraps" $W/d-gate5
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8e audio packets of source and rewrap equal" $W/d-audio
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8f raw boxes, tapt and ffprobe tags of the synthetic source kept" $W/d-raw
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8g tmcd packets and timecode tags of the time code source equal" $W/d-tc
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8h hdlr boxes of every track of the time code source equal" $W/d-hdlr
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  gate "8 coverage: equal decodes >= $MIN, audio compares >= $MIN_AUDIO" $W/d-cover
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  : > $W/all.diff
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  for d in d-fmp4w d-packets d-stderr d-decode d-diff d-gate5 d-audio d-raw d-tc d-hdlr d-cover; do
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    [ -s $W/$d ] && { echo "=== $d"; cat $W/$d; } >> $W/all.diff
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  done
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  if [ -s $W/all.diff ]; then
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    { echo; echo "first 100 diff lines:"; echo; head -n 100 $W/all.diff | sed 's/^/    /'; } >> "$REP/summary.md"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
    head -n 5000 $W/all.diff > "$REP/fmp4.diff"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  fi
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  rm -rf $W
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
  return $bad
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
}
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio

  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
[ $# -eq 1 ] || { echo "usage: fmp4.sh <report-dir>" >&2; exit 2; }
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
full "$1"
  [ -s $W/aacsrc ] || echo "no AAC source with priming was built" >> $W/d-audio
