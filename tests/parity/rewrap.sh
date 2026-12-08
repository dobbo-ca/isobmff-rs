#!/bin/sh
# AVIF writer oracle of isobmff-rs (docs/parity.md, "AVIF writer"). CI only, called by
# .github/ci/Dockerfile (stage `rewrap`) from the repo root:
#   rewrap.sh <report-dir>     every AVIF of the libavif test data that examples/avifw.rs can
#                              represent is rewritten with isobmff::write_avif; libavif (with dav1d)
#                              must decode the original and the rewrap to the same bytes (avif-dump);
#                              the report is summary.md and rewrap.diff; the caller writes `status`
#                              (0 only when every gate passed)
# Binaries on PATH: avifw (examples/avifw.rs), avif-dump (tests/parity/c/avif_dump.c, libavif with
# dav1d), avif-oracle and heif-oracle (tests/parity/c). The corpus is the BuildKit cache mount of
# fetch.sh at /data, as in run.sh.
# Environment: REWRAP_MIN_EQUAL (default 20): the least number of files whose decoded outputs are
# compared and equal, so a decoder that did not work (every file "not decodable") fails the gate
# instead of passing it empty. REWRAP_HEIF_FILES (default 25): how many rewrapped files libheif loads.
set -u
export LC_ALL=C
W=/work-rw
D=${DATA:-/data}
LIST=${DATA_LIST:-/data.list}
MIN=${REWRAP_MIN_EQUAL:-20}
HEIF_N=${REWRAP_HEIF_FILES:-25}
KNOWN=tests/parity/rewrap-known-differences.tsv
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

# The AVIF files of the libavif test data: "name<TAB>path", name = path under the source with / as __.
corpus() {
  while IFS=$tab read -r name key; do
    [ "$name" = libavif ] || continue
    find "$D/v/$key/$name" -type f -name '*.avif' | while IFS= read -r f; do
      n=$(printf '%s' "${f#"$D/v/$key/"}" | sed 's#/#__#g')
      printf '%s\t%s\n' "$n" "$f"
    done
  done < "$LIST" | sort
}

# loads <tool> <dir> <marker> <names-file> <diff-file>: the first line of <dir>/<name>/<marker> must be ok.
loads() {
  : > "$5"; cnt=0
  while IFS= read -r n; do
    l=; [ -f "$2/$n/$3" ] && read -r l < "$2/$n/$3"
    if [ "$l" = ok ]; then cnt=$((cnt + 1)); else echo "$n$tab$1 does not load the rewrap" >> "$5"; fi
  done < "$4"
  echo "$cnt"
}

full() {
  REP=$1 bad=0
  rm -rf $W; mkdir -p "$REP" $W/out
  corpus > $W/files
  total=0 rewrapped=0 equal=0 skipped=0 undecodable=0 known=0
  : > $W/d-avifw; : > $W/d-decode; : > $W/d-diff; : > $W/d-stale; : > $W/skip-reasons; : > $W/names
  while IFS=$tab read -r n f; do
    total=$((total + 1))
    reason=$(avifw "$f" "$W/out/$n" 2> $W/err); rc=$?
    case $rc in
      0) ;;
      10) skipped=$((skipped + 1)); echo "${reason#skip"$tab"}" >> $W/skip-reasons; continue ;;
      *) echo "$n${tab}avifw failed: $(head -n 1 $W/err)" >> $W/d-avifw; rm -f "$W/out/$n"; continue ;;
    esac
    rewrapped=$((rewrapped + 1))
    echo "$n" >> $W/names
    avif-dump "$f" > $W/a.bin 2> /dev/null || {
      undecodable=$((undecodable + 1)); continue
    }
    avif-dump "$W/out/$n" > $W/b.bin 2> $W/err || {
      echo "$n${tab}the rewrap does not decode: $(head -n 1 $W/err)" >> $W/d-decode; continue
    }
    why=$(awk -F"$tab" -v n="$n" '$1 == n { print $2; exit }' $KNOWN)
    if cmp -s $W/a.bin $W/b.bin; then
      equal=$((equal + 1))
      [ -z "$why" ] || echo "stale known difference: $n is now equal" >> $W/d-stale
    elif [ -n "$why" ]; then
      known=$((known + 1))
    else
      { echo "=== $n"; cmp $W/a.bin $W/b.bin; head -n 7 $W/a.bin > $W/a.h; head -n 7 $W/b.bin > $W/b.h; diff $W/a.h $W/b.h; } >> $W/d-diff 2>&1
    fi
  done < $W/files

  mkdir -p $W/ao; avif-oracle $W/out $W/ao 2> $W/ao.err
  libavif_ok=$(loads avif-oracle $W/ao avif.txt $W/names $W/d-loads-avif)
  head -n "$HEIF_N" $W/names > $W/heif-names
  mkdir -p $W/ho $W/hin
  while IFS= read -r n; do ln "$W/out/$n" "$W/hin/$n"; done < $W/heif-names
  heif-oracle $W/hin $W/ho 2> $W/ho.err
  heif_ok=$(loads heif-oracle $W/ho graph.txt $W/heif-names $W/d-loads-heif)
  heif_n=$(wc -l < $W/heif-names | tr -d ' ')

  [ "$equal" -ge "$MIN" ] || echo "only $equal files compared and equal, want at least $MIN" > $W/d-cover
  {
    echo "## isobmff-rs AVIF writer: rewrap parity"; echo
    echo "| quantity | count |"; echo "|---|---|"
    echo "| AVIF files of the libavif test data | $total |"
    echo "| skipped, not representable by the writer | $skipped |"
    echo "| rewrapped | $rewrapped |"
    echo "| original not decodable by libavif with dav1d, not compared | $undecodable |"
    echo "| decoded outputs byte-equal | $equal |"
    echo "| decoded outputs different, listed in rewrap-known-differences.tsv | $known |"
    echo "| rewraps loaded by libavif (avif-oracle) | $libavif_ok / $rewrapped |"
    echo "| rewraps loaded by libheif (heif-oracle, first $heif_n) | $heif_ok / $heif_n |"
    if [ -s $W/skip-reasons ]; then
      echo; echo "skipped files by reason:"; echo; echo "| reason | files |"; echo "|---|---|"
      sort $W/skip-reasons | uniq -c | while read -r c r; do echo "| $r | $c |"; done
    fi
    echo; echo "| gate | result |"; echo "|---|---|"
  } > "$REP/summary.md"
  gate "7 avifw wrote every file it did not skip" $W/d-avifw
  gate "7 libavif decodes the rewraps" $W/d-decode
  gate "7 decoded original equals decoded rewrap" $W/d-diff
  gate "7 stale known differences" $W/d-stale
  gate "7 avif-oracle loads the rewraps" $W/d-loads-avif
  gate "7 heif-oracle loads the rewraps" $W/d-loads-heif
  gate "7 coverage: equal decodes >= $MIN" $W/d-cover
  : > $W/all.diff
  for d in d-avifw d-decode d-diff d-stale d-loads-avif d-loads-heif d-cover; do
    [ -s $W/$d ] && { echo "=== $d"; cat $W/$d; } >> $W/all.diff
  done
  if [ -s $W/all.diff ]; then
    { echo; echo "first 100 diff lines:"; echo; head -n 100 $W/all.diff | sed 's/^/    /'; } >> "$REP/summary.md"
    head -n 5000 $W/all.diff > "$REP/rewrap.diff"
  fi
  head -n 5000 $W/ao.err > "$REP/avif-oracle.err" 2>/dev/null
  head -n 5000 $W/ho.err > "$REP/heif-oracle.err" 2>/dev/null
  rm -rf $W
  return $bad
}

[ $# -eq 1 ] || { echo "usage: rewrap.sh <report-dir>" >&2; exit 2; }
full "$1"
