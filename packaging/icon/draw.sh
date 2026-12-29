#!/bin/sh
# Draws `niquincast.svg` as what Windows and the windows of the programs take:
# the `.ico`, with every size that Windows shows, and a `.png` of the largest.
# Both are kept beside it, so that nobody needs ImageMagick to build. To be run
# after the drawing was changed.
set -eu
cd "$(dirname "$0")"

pictures=../../target/icon
mkdir -p "$pictures"
set --
for size in 16 20 24 32 40 48 64 256; do
    # The drawing is 64 wide at the 96 dots an inch of an SVG. Each size is
    # drawn anew, because one made smaller from another is blurred.
    magick -background none -density $((size * 96 / 64)) niquincast.svg \
        -strip "PNG32:$pictures/$size.png"
    set -- "$@" "$pictures/$size.png"
done
# The largest as a PNG, which Windows takes and which is a fiftieth of the size.
magick "$@" -define icon:png-compression-size=256 niquincast.ico
cp "$pictures/256.png" niquincast.png
