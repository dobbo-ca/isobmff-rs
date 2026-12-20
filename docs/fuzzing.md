# Fuzzing

`tests/fuzz` is a cargo-fuzz crate (run with `--fuzz-dir tests/fuzz`); it is the only place that
depends on `libfuzzer-sys`. One target per entry point. Each runs with small `Limits` and checks
that the call returns (never panics, never hangs); an error may be any variant. Parser targets
call `isobmff::__fuzz::*` (hidden, `fn(&[u8], &Limits) -> Result<(), Error>` on a raw box payload; `entry` returns `Result<(u64, u64), Error>`, the counted and walked children, so the target can assert they are equal).

| Target | Entry point | Checks |
|---|---|---|
| `parse` | `parse` on the whole input, then every graph call and `metadata` | graph building, every `Image`, item bytes, no panic |
| `read` | `read` over a `Cursor` | equals `parse` on the same bytes (`Ok` and `Err`) |
| `boxes` | `__fuzz::boxes` | box tree walked to `max_depth`, size/largesize/uuid headers |
| `iloc` | `__fuzz::iloc` | iloc v0..v2 parse and extent resolution, construction method 2 over neighbouring items |
| `iinf` | `__fuzz::iinf` | iinf and infe v0..v3 |
| `iref` | `__fuzz::iref` | iref v0/v1 |
| `ipma` | `__fuzz::ipma` | ipma v0/v1, both flag widths |
| `ipco` | `__fuzz::ipco` | every property parser |
| `derived` | `__fuzz::grid` and `__fuzz::iovl` | grid and overlay payloads |
| `tmap` | `__fuzz::tmap` | ISO 21496-1 payload, both layouts |
| `movie` | `__fuzz::movie` | `parse_movie` on the whole input (`moov` and every `moof`: `trex`, `tfhd`, `tfdt`, `trun`), then for every track a walk of its first 65 536 samples (moov and fragment samples), the same walk of `presentation()`, `sync_samples(4)` and `sync_sample_at` at `i64::MIN`, 0 and `i64::MAX`, over `Cursor::new(data)` (the walks stop at a sample number above twice the input length, so they need no sample-count skip), then `Movie::facts(&[])` and `children` on every extent of every `RawBoxes` (and every `MetaBox`, `Tapt` and sample entry), no panic |
| `movie_read` | `read_movie` over a `Cursor` | equals `parse_movie` (`Ok` and `Err`; each `moof` is copied and parsed in turn), and the first 256 samples of every track are equal |
| `movie_entry` | `__fuzz::entry` | the payload of a visual sample entry (78 fixed bytes, then children) through `parse_entry`; the `ChildCounts` (a type-less `colr` in `colr_other` included) sum to the number of children walked |
| `movie_meta` | `__fuzz::meta` | the payload of a `meta` box as a child of a `trak`: both forms (a zero first word, a child size, neither), `hdlr`, `keys`, `ilst` and the `iloc` file-offset fact (v0..v2, every field width), no panic |
| `transform` | `apply_transforms` and `transformed_size` | up to 160 x 160 planes, any chroma, 8 or 16 bits per plane, extra planes, up to six transforms with arbitrary clap fields, generous or small limits; no panic; with a valid layout, `Ok` from `transformed_size`, generous limits and no cancel, `apply_transforms` must return `Ok` (with small limits only `LimitExceeded` is allowed besides); on `Ok` the output size equals `transformed_size`, the layout is valid, and rotating 4 times or mirroring twice restores the input |
| `mini` | `__fuzz::mini` | the bit header and chunks of a `mini` box, then the graph built from it (the `ftyp` minor version is `avif` for an even length, `heic` for an odd one) |

Every target uses a `max_alloc` far below `-malloc_limit_mb=512`; a peak above it is a bug in the
charging.

## CI

`.github/workflows/fuzz.yml` runs weekly, Monday 12:23 UTC (`cron: '23 12 * * 1'`), and on
`workflow_dispatch`; never on push or pull request. Matrix over the sixteen targets with
`max-parallel: 2` (x86 only: no SIMD, so no arm64 job; the conventions ask for a fuzz-arm64 matrix, left out on purpose). Each target runs
`cargo +nightly fuzz run --fuzz-dir tests/fuzz <target> ... -- -max_total_time=$MAX_TOTAL_TIME
-timeout=60 -rss_limit_mb=2048 -malloc_limit_mb=512`. Crash artifacts are uploaded; the grown
corpus is kept in the Actions cache.

Seeds are the first 64 KiB of every parity corpus file (the MP4 files up to 1 MiB whole, as their `moov` is often
past 64 KiB), plus `tests/data/fuzz-grown`, which fuzz.yml passes as a corpus dir. The seeds are cut
(`tests/parity/run.sh gather`) in the RUN of the `data` stage of `.github/ci/Dockerfile` that fetches the
corpus, into `/seeds` in the layer, and the `fuzz` stage copies them to `tests/fuzz/seeds`. The corpus cache
mount is not saved to the Actions cache, so a fuzz job whose `data` layer comes from that cache finds the
mount empty; the seeds in the layer do not depend on it. A source of `/data.list` that is missing fails
the build, and each fuzz job prints `corpus seeds <target>: N` before it starts.

Fuzzing runs in CI only. Dispatch a 15-minute run per target:

```
gh workflow run fuzz.yml --ref <branch> -f max_total_time=900
gh workflow run fuzz.yml --ref <branch> -f only=tmap
```

## Fuzz hours

2.5 h, 0 crashes: fuzz.yml run 44581507012 on main 68eaa95, 10 targets x 900 s.

Five targets (`iloc`, `iinf`, `iref`, `ipma`, `ipco`) and `derived`, `tmap`, `mini` and `movie_entry` take a raw box or
item payload, which a whole-file seed never reaches. `tests/fuzz/payload-seeds/<target>/` holds
small hand-written payloads for them; the workflow passes that directory as an extra seed dir.
The `movie` and `movie_read` targets take whole files, but a fragmented file is rare in a corpus cut at
64 KiB, so `payload-seeds/movie/fragmented` and `payload-seeds/movie_read/fragmented` (the same 476 bytes,
written with `printf`: `ftyp`, `moov` with `mvex`/`trex`, one `moof` with `tfhd`, `tfdt` and `trun`, `mdat`)
seed the fragment parsers. `tests/movie.rs` parses that file, so a change to the format shows there.
`payload-seeds/movie_entry` has one visual entry payload per listed child (`pasp`, `colr` nclx, nclc and prof, `clap`, `mdcv`, `clli`, `amve`, `btrt`, `fiel`, `dvcC`, `dvvC`) and one with a QuickTime 4-byte terminator, each 78 zero bytes (with a data reference index of 1) then the children, written with `printf`.
`movie_meta` takes a `meta` payload, which a whole-file seed never reaches: `payload-seeds/movie_meta/` holds a FullBox
`meta` and a plain one (`hdlr`, `keys`, `ilst`, and for the first an `iloc` v0) and two built around an `iloc` (v1 with a
method 0 extent of length 0, v2 with method 2). `tests/movie_raw.rs` parses them.
