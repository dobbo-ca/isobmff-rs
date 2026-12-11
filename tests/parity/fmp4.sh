#!/bin/sh
# Fragmented MP4 writer oracle of isobmff-rs (docs/parity.md, "Fragmented MP4 writer"). CI only,
# called by .github/ci/Dockerfile (stage `fmp4`) from the repo root:
#   fmp4.sh <report-dir>     every corpus file with an `av01` track that examples/fmp4w.rs can
#                            represent is rewritten with isobmff::MovieWriter; ffprobe must read the
#                            same packets from the source and the rewrap, without errors, ffmpeg must
#                            decode both to the same frames, and the rewraps go through gate 5
#                            (isobmff-oracle mp4 against ffprobe); a rewrap with audio (the
#                            `soun` tracks copied by fmp4w) must give the same audio packets
#                            (ffmpeg -c copy -f framemd5) as the source; each av01 .mp4 is also
#                            muxed with a corpus AAC track (stream copy) so that this runs; a
#                            synthetic source (rawsrc, examples/rawbox.rs) with uuid, moov/udta,
#                            moov/meta, trak/udta and trak/tapt must keep them in its rewrap byte for
#                            byte, with the same ffprobe tags (gate 8f); the report
#                            is summary.md and fmp4.diff; the caller writes `status` (0 only when
#                            every gate passed)
# Binaries on PATH: fmp4w (examples/fmp4w.rs), rawbox (examples/rawbox.rs), isobmff-oracle
# (examples/oracle.rs), ffprobe, ffmpeg and gawk. The corpus is the BuildKit cache mount of fetch.sh at /data, as in run.sh.
# Environment: FMP4_MIN_EQUAL (default 3): the least number of files whose decoded frames are
# compared and equal, so a decoder that did not work fails the gate instead of passing it empty;
# FMP4_MIN_AUDIO (default 1): the least number of rewraps whose audio packets are compared.
set -u
export LC_ALL=C
W=/work-fmp4
D=${DATA:-/data}
LIST=${DATA_LIST:-/data.list}
MIN=${FMP4_MIN_EQUAL:-3}
tab=$(printf '\t')

# gate <label> <diff-file>: an empty or missing diff passes.
gate() {
  lines=$(cat "$2" 2>/dev/null | wc -l); lines=$((lines + 0))
  if [ "$lines" -eq 0 ]; then
    echo "| $1 | ok |" >> "$REP/summary.md"; rm -f "$2"
  else
    echo "| $1 | FAIL, $lines diff lines |" >> "$REP/summary.md"; bad=1
  fi
}

# Every corpus file: "name<TAB>path", name = path under the source with / as __.
corpus() {
  while IFS=$tab read -r name key; do
    find "$D/v/$key/$name" -type f | while IFS= read -r f; do
      n=$(printf '%s' "${f#"$D/v/$key/"}" | sed 's#/#__#g')
      printf '%s\t%s\n' "$n" "$f"
    done
  done < "$LIST" | sort
}

# packets <file> <tmp> <id>: the `s` and `at` lines of ffprobe-tracks.sh for track <id>, with the
# byte position (field 4 of `s`) blanked: the rewrap moves every sample.
packets() {
  sh tests/parity/ffprobe-tracks.sh "$1" "$2" |
    awk -v id="$3" '($1 == "s" || $1 == "at") && $2 == id { if ($1 == "s") $4 = "-"; print }'
}

# mixes: the corpus has no av01 MP4 with audio, so every av01 .mp4 of $W/files is muxed (stream
# copy, no encoder) with the first AAC track of a corpus .mp4; ffmpeg's mov muxer writes the AAC
# edit list and `roll` sample group. Prints "mix__name<TAB>path" per mixed file.
mixes() {
  mkdir -p $W/mix; : > $W/av1; aac=
  while IFS=$tab read -r n f; do
    case $f in *.mp4) ;; *) continue ;; esac
    c=" $(ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$f" 2> /dev/null | tr '\n' ' ')"
    case $c in *" av1 "*) printf '%s\t%s\n' "$n" "$f" >> $W/av1 ;; esac
    if [ -z "$aac" ]; then case $c in *" aac "*) aac=$f ;; esac; fi
  done < $W/files
  [ -n "$aac" ] || return 0
  while IFS=$tab read -r n f; do
    ffmpeg -nostdin -v error -i "$f" -i "$aac" -map 0:v:0 -map 1:a:0 -c copy -shortest "$W/mix/$n" 2> /dev/null &&
      printf 'mix__%s\t%s\n' "$n" "$W/mix/$n"
  done < $W/av1
}

# rawsrc: the synthetic source of gate 8f, from the first av01 .mp4 of $W/av1 that works: its video
# stream copied by ffmpeg with format tags (moov/udta), then `rawbox insert` adds a top-level uuid,
# a moov/meta, a trak/udta and a trak/tapt; fmp4w must rewrap it. Prints "raw__synthetic.mp4<TAB>path".
rawsrc() {
  mkdir -p $W/raw
  while IFS=$tab read -r n f; do
    ffmpeg -nostdin -v error -y -i "$f" -map 0:v:0 -c copy -metadata title='fmp4w raw source' \
      -metadata comment=synthetic $W/raw/a.mp4 2>> $W/raw/log &&
      rawbox insert $W/raw/a.mp4 $W/raw/synthetic.mp4 2>> $W/raw/log &&
      fmp4w $W/raw/synthetic.mp4 $W/raw/probe.mp4 >> $W/raw/log 2>&1 &&
      { printf 'raw__synthetic.mp4\t%s\n' "$W/raw/synthetic.mp4"; return 0; }
  done < $W/av1
}

# tags <file>: the stream and format tags of ffprobe, without the ftyp ones (the copy writes its own)
# and the stream `encoder` (ffmpeg's name for the compressorname, "AOM Coding" in the copy's av01).
tags() {
  ffprobe -v error -show_entries stream_tags:format_tags "$1" 2>&1 |
    grep -v -e '^TAG:major_brand=' -e '^TAG:minor_version=' -e '^TAG:compatible_brands=' |
    gawk '/^\[STREAM\]/ { s = 1 } /^\[\/STREAM\]/ { s = 0 } !(s && /^TAG:encoder=/)'
}

# rawcheck <source> <copy>: gate 8f. Every udta, meta and uuid box of the source (rawbox dump) is in
# the copy byte for byte, the tapt children have the same sizes, and ffprobe reads the same tags.
rawcheck() {
  rawbox dump "$1" $W/raw/a && rawbox dump "$2" $W/raw/b || { echo "rawbox dump failed"; return; }
  for k in top.uuid.0 moov.udta.0 moov.meta.0 trak1.udta.0 trak1.tapt; do
    [ -f $W/raw/a/$k ] || echo "the synthetic source has no $k"
  done
  diff -r $W/raw/a $W/raw/b
  tags "$1" > $W/raw/a.tags; tags "$2" > $W/raw/b.tags
  grep -q '^TAG:title=fmp4w raw source$' $W/raw/a.tags || echo "ffprobe: the source has no title tag"
  grep -q '^TAG:com.example.synthetic=raw meta$' $W/raw/a.tags || echo "ffprobe: the source has no mdta tag"
  diff $W/raw/a.tags $W/raw/b.tags
}

full() {
  REP=$1 bad=0
  rm -rf $W; mkdir -p "$REP" $W/out $W/m $W/t
  corpus > $W/files
  mixes > $W/mixed; cat $W/mixed >> $W/files
  rawsrc > $W/rawsrc; cat $W/rawsrc >> $W/files
  total=0 rewrapped=0 equal=0 skipped=0 undecodable=0 audio=0 dropped=0 noraw=0
  mixed=$(wc -l < $W/mixed); mixed=$((mixed + 0))
  MIN_AUDIO=${FMP4_MIN_AUDIO:-1}
  : > $W/d-fmp4w; : > $W/d-packets; : > $W/d-stderr; : > $W/d-decode; : > $W/d-diff; : > $W/d-gate5
  : > $W/d-audio
  : > $W/skip-reasons
  # The loop reads $W/files on stdin: every ffmpeg in it needs -nostdin, or ffmpeg reads the next
  # file names as key commands (it cut "raw_" from raw__synthetic.mp4 and can skip a file).
  while IFS=$tab read -r n f; do
    total=$((total + 1))
    reason=$(fmp4w "$f" "$W/out/$n" 2> $W/err); rc=$?
    case $rc in
      0) ;;
      10) skipped=$((skipped + 1)); echo "${reason#skip"$tab"}" >> $W/skip-reasons; continue ;;
      *) echo "$n${tab}fmp4w failed: $(head -n 1 $W/err)" >> $W/d-fmp4w; rm -f "$W/out/$n"; continue ;;
    esac
    rewrapped=$((rewrapped + 1))
    ! grep -q '^raw not copied' $W/err || noraw=$((noraw + 1))
    id=$(ffprobe -v error -show_entries stream=id -of csv=p=0 "$W/out/$n" 2> /dev/null | head -n 1)
    id=$((${id:-0} + 0))
    # (a) the same packets, (b) no ffprobe error on the rewrap.
    packets "$f" $W/t/a "$id" > $W/a.txt
    packets "$W/out/$n" $W/t/b "$id" > $W/b.txt
    if [ ! -s $W/b.txt ] || ! cmp -s $W/a.txt $W/b.txt; then
      { echo "=== $n (track $id)"; diff $W/a.txt $W/b.txt | head -n 40; } >> $W/d-packets
    fi
    if [ "$(cat $W/t/b.rc)" != 0 ] || [ -s $W/t/b.err ]; then
      { echo "=== $n"; head -n 10 $W/t/b.err; } >> $W/d-stderr
    fi
    # (e) the same audio packets (times, sizes, hashes), when the rewrap carries audio.
    if [ -n "$(ffprobe -v error -select_streams a -show_entries stream=index -of csv=p=0 "$W/out/$n" 2> /dev/null)" ]; then
      audio=$((audio + 1))
      ffmpeg -nostdin -v error -i "$f" -map 0:a -c copy -f framemd5 - > $W/a.fmd5 2> /dev/null
      ffmpeg -nostdin -v error -i "$W/out/$n" -map 0:a -c copy -f framemd5 - > $W/b.fmd5 2> /dev/null
      if [ ! -s $W/b.fmd5 ] || ! cmp -s $W/a.fmd5 $W/b.fmd5; then
        { echo "=== $n (audio)"; diff $W/a.fmd5 $W/b.fmd5 | head -n 40; } >> $W/d-audio
      fi
    elif grep -q '^audio not copied' $W/err; then
      # fmp4w refused the soun tracks (CopiedTrack::read); a mixed file must keep its audio.
      dropped=$((dropped + 1))
      case $n in mix__*) echo "$n${tab}$(grep '^audio not copied' $W/err | head -n 1)" >> $W/d-audio ;; esac
    fi
    # (c) the same decoded frames.
    ffmpeg -nostdin -v error -i "$f" -map "0:i:$id" -f md5 - > $W/a.md5 2> /dev/null || {
      undecodable=$((undecodable + 1)); continue
    }
    ffmpeg -nostdin -v error -i "$W/out/$n" -map "0:i:$id" -f md5 - > $W/b.md5 2> $W/err || {
      echo "$n${tab}the rewrap does not decode: $(head -n 1 $W/err)" >> $W/d-decode; continue
    }
    if cmp -s $W/a.md5 $W/b.md5; then
      equal=$((equal + 1))
    else
      echo "$n${tab}decoded frames differ" >> $W/d-diff
    fi
  done < $W/files

  # (d) gate 5 on the rewraps: the tracks of isobmff-rs against ffprobe.
  isobmff-oracle mp4 $W/out $W/m 2> $W/m.err || echo "isobmff-oracle mp4 failed" >> $W/d-gate5
  for p in $W/out/*; do
    [ -f "$p" ] || continue
    n=${p##*/}
    sh tests/parity/ffprobe-tracks.sh "$p" $W/t/g > $W/t/g.txt 2> /dev/null
    fe=0
    [ "$(cat $W/t/g.rc 2> /dev/null)" = 0 ] || fe=1
    [ ! -s $W/t/g.err ] || fe=1
    gawk -M -v fferr=$fe -f tests/parity/mp4cmp.awk "$W/m/$n/tracks.txt" $W/t/g.txt > $W/d1 2>&1
    [ ! -s $W/d1 ] || { echo "=== $n"; head -n 40 $W/d1; } >> $W/d-gate5
  done

  # (f) the raw boxes and tapt of the synthetic source.
  # The source is rewrapped here again, so the check does not depend on the loop's output name.
  if [ -s $W/rawsrc ] && fmp4w $W/raw/synthetic.mp4 $W/raw/copy.mp4 > /dev/null 2>> $W/raw/log; then
    rawcheck $W/raw/synthetic.mp4 $W/raw/copy.mp4 > $W/d-raw 2>&1
  else
    { echo "no synthetic raw-box source was built and rewrapped"; head -n 20 $W/raw/log 2> /dev/null; } > $W/d-raw
  fi

  [ "$equal" -ge "$MIN" ] || echo "only $equal files compared and equal, want at least $MIN" > $W/d-cover
  [ "$audio" -ge "$MIN_AUDIO" ] ||
    echo "only $audio rewraps with audio compared, want at least $MIN_AUDIO" >> $W/d-cover
  {
    echo "## isobmff-rs fragmented MP4 writer: rewrap parity"; echo
    ffprobe -version | head -n 1; echo
    echo "| quantity | count |"; echo "|---|---|"
    echo "| corpus files | $total |"
    echo "| skipped, no av01 track or not representable | $skipped |"
    echo "| rewrapped | $rewrapped |"
    echo "| av01 files muxed with an AAC track (mix__) | $mixed |"
    echo "| rewrapped with audio, audio packets compared | $audio |"
    echo "| rewrapped without their audio (CopiedTrack::read refused it) | $dropped |"
    echo "| rewrapped without their udta/meta/uuid (a meta iloc at file offsets) | $noraw |"
    echo "| source not decodable by ffmpeg, not compared | $undecodable |"
    echo "| decoded frames equal | $equal |"
    if [ -s $W/skip-reasons ]; then
      echo; echo "skipped files by reason:"; echo; echo "| reason | files |"; echo "|---|---|"
      sort $W/skip-reasons | uniq -c | while read -r c r; do echo "| $r | $c |"; done
    fi
    echo; echo "| gate | result |"; echo "|---|---|"
  } > "$REP/summary.md"
  gate "8 fmp4w wrote every file it did not skip" $W/d-fmp4w
  gate "8a ffprobe packets of source and rewrap equal" $W/d-packets
  gate "8b ffprobe reads the rewraps without errors" $W/d-stderr
  gate "8c ffmpeg decodes the rewraps" $W/d-decode
  gate "8c decoded source equals decoded rewrap" $W/d-diff
  gate "8d gate 5 on the rewraps" $W/d-gate5
  gate "8e audio packets of source and rewrap equal" $W/d-audio
  gate "8f raw boxes, tapt and ffprobe tags of the synthetic source kept" $W/d-raw
  gate "8 coverage: equal decodes >= $MIN, audio compares >= $MIN_AUDIO" $W/d-cover
  : > $W/all.diff
  for d in d-fmp4w d-packets d-stderr d-decode d-diff d-gate5 d-audio d-raw d-cover; do
    [ -s $W/$d ] && { echo "=== $d"; cat $W/$d; } >> $W/all.diff
  done
  if [ -s $W/all.diff ]; then
    { echo; echo "first 100 diff lines:"; echo; head -n 100 $W/all.diff | sed 's/^/    /'; } >> "$REP/summary.md"
    head -n 5000 $W/all.diff > "$REP/fmp4.diff"
  fi
  rm -rf $W
  return $bad
}

[ $# -eq 1 ] || { echo "usage: fmp4.sh <report-dir>" >&2; exit 2; }
full "$1"
