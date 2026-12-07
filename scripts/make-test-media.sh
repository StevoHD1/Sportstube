#!/bin/bash
# Makes the ProRes test clips the macOS media tests and benchmarks use.
# Needs ffmpeg (brew install ffmpeg).
#
# Usage: scripts/make-test-media.sh <folder>
set -euo pipefail

out="${1:?usage: make-test-media.sh <folder>}"
mkdir -p "$out"
ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }

# ProRes 422 HQ, 1080p59.94, 2 s, stereo 48 kHz tone.
ff -f lavfi -i "testsrc2=size=1920x1080:rate=60000/1001" \
   -f lavfi -i "sine=frequency=1000:sample_rate=48000" \
   -frames:v 120 -t 2 -c:v prores_ks -profile:v 3 -vendor apl0 \
   -c:a pcm_s24le -ac 2 "$out/hq-1080p5994.mov"

# ProRes 4444 with a half-transparent alpha channel, 1080p59.94, 1 s.
ff -f lavfi -i "testsrc2=size=1920x1080:rate=60000/1001,format=rgba,colorchannelmixer=aa=0.5" \
   -frames:v 60 -c:v prores_ks -profile:v 4 -vendor apl0 -pix_fmt yuva444p10le \
   -alpha_bits 16 "$out/4444-alpha-1080p5994.mov"

# For benchmarks: ProRes 422 HQ and 4444, 2160p59.94, 2 s.
ff -f lavfi -i "testsrc2=size=3840x2160:rate=60000/1001" \
   -frames:v 120 -c:v prores_ks -profile:v 3 -vendor apl0 "$out/hq-2160p5994.mov"
ff -f lavfi -i "testsrc2=size=3840x2160:rate=60000/1001,format=rgba,colorchannelmixer=aa=0.5" \
   -frames:v 120 -c:v prores_ks -profile:v 4 -vendor apl0 -pix_fmt yuva444p10le \
   -alpha_bits 16 "$out/4444-alpha-2160p5994.mov"

ls -la "$out"
