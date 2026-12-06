#!/usr/bin/env bash
# The sample pages through the renderer and through PP3. Run from the repository root:
#   samples/pipeline.sh collect   gather samples/*/out/*.nap into tmp/samples/all/pages
#   samples/pipeline.sh render    each page at the sizes below, and as the oracle shows it to PP3
#   samples/pipeline.sh capture   each page in PP3, a fresh PP3 per page, eight at once (about 20 minutes)
#   samples/pipeline.sh compare   the renderer against PP3 at 640 x 480 (docs/verification.md)
#   samples/pipeline.sh widen     each page converted to NeoTeletext's 960 x 540 raster (DEC-7716),
#                                 beside it as out/NAME.960x540.nap with its preview out/NAME-960x540.png
# Everything else is written under tmp/samples/all; the converted copies and their previews are
# ignored by git (.gitignore), like everything the pipeline makes.
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH
all=tmp/samples/all
font=$HOME/devel/teletext-reference/NAPLPS/fonts-extracted/data/microstar.strokes
render=target/release/naplps-render
oracle=target/release/naplps-oracle
shards=8

case "${1:-}" in
collect)
    rm -rf "$all"
    mkdir -p "$all/pages"
    for page in samples/*/out/*.nap; do
        case "$page" in *.960x540.nap) continue ;; esac
        cp "$page" "$all/pages/"
    done
    ls "$all/pages" | wc -l
    ;;
render)
    cargo build --quiet --release -p naplps-render -p naplps-oracle
    for size in 256x200 320x200 512x400 640x480 480x500 480x460 600x576; do
        mkdir -p "$all/$size"
        for page in "$all"/pages/*.nap; do
            name=$(basename "$page" .nap)
            "$render" --width "${size%x*}" --height "${size#*x}" --font "$font" "$page" "$all/$size/$name.ppm"
            ffmpeg -loglevel error -y -i "$all/$size/$name.ppm" "$all/$size/$name.png"
            rm "$all/$size/$name.ppm"
        done
    done
    # As the oracle shows a page to PP3, for the comparison.
    mkdir -p "$all/ours"
    for page in "$all"/pages/*.nap; do
        name=$(basename "$page" .nap)
        "$render" --preamble --dac-bits 6 --font "$font" "$page" "$all/ours/$name.ppm"
    done
    ;;
capture)
    mkdir -p "$all/pp3"
    ls "$all"/pages/*.nap > "$all/list.txt"
    for shard in $(seq 0 $((shards - 1))); do
        awk -v n="$shards" -v s="$shard" 'NR % n == s' "$all/list.txt" > "$all/shard-$shard.txt"
        (
            # shellcheck disable=SC2046 # one argument per page file is intended
            "$oracle" capture --fresh --out "$all/pp3-shard-$shard" --work "$all/work-$shard" $(cat "$all/shard-$shard.txt") > "$all/shard-$shard.log" 2>&1 || echo "shard $shard failed" >> "$all/capture-failures.txt"
        ) &
    done
    wait
    cp "$all"/pp3-shard-*/*.png "$all/pp3/"
    ls "$all/pp3" | wc -l
    cat "$all/capture-failures.txt" 2>/dev/null || true
    ;;
compare)
    # Channel 4 allows one step of a 6-bit colour register: PP3 truncates page-defined colours.
    for channel in 0 4; do
        for displacement in 1 2; do
            "$oracle" compare --channel "$channel" --displacement "$displacement" "$all/pp3" "$all/ours" > "$all/compare-c$channel-d$displacement.txt" || true
        done
    done
    grep -c ": pass" "$all"/compare-c*.txt || true
    ;;
widen)
    # The converted copy beside each page, its verification by drawing (the original in PP3's
    # view against the copy, side by side) under tmp/samples/widen, and the copy's preview on
    # the 960 x 540 raster. A refused page has no copy; its report says why.
    cargo build --quiet --release -p naplps-render
    widen=tmp/samples/widen
    rm -rf "$widen"
    mkdir -p "$widen"
    rm -f samples/*/out/*.960x540.nap samples/*/out/*-960x540.png
    converted=0
    refused=0
    for page in samples/*/out/*.nap; do
        name=$(basename "$page" .nap)
        copy="${page%.nap}.960x540.nap"
        status=0
        "$render" convert --font "$font" --report "$widen/$name.txt" --compare "$widen/$name.ppm" "$page" "$copy" > /dev/null || status=$?
        case $status in
        0)
            converted=$((converted + 1))
            ffmpeg -loglevel error -y -i "$widen/$name.ppm" "$widen/$name.png"
            rm "$widen/$name.ppm"
            "$render" --font "$font" "$copy" "$widen/$name-960x540.ppm"
            ffmpeg -loglevel error -y -i "$widen/$name-960x540.ppm" "${page%.nap}-960x540.png"
            rm "$widen/$name-960x540.ppm"
            ;;
        1) refused=$((refused + 1)) ;;
        *) echo "$page: the conversion failed" >&2; exit 1 ;;
        esac
    done
    echo "converted $converted, refused $refused"
    ;;
*)
    echo "usage: samples/pipeline.sh collect|render|capture|compare|widen" >&2
    exit 2
    ;;
esac
