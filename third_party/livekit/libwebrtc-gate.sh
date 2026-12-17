#!/bin/bash
# Licence gate for one libwebrtc build folder (ADR-050, #983): fails when what ships could carry GPL, LGPL or AGPL code.
# Usage: libwebrtc-gate.sh <folder with LICENSE.md, args.gn and lib/>. libwebrtc.yml runs it on every build, and
# first on a planted LGPL entry, which must fail.
set -u
dir=${1:?usage: libwebrtc-gate.sh <build folder>}
bad=0
fail() { echo "::error::$1"; bad=1; }

lic="$dir/LICENSE.md"
if [ ! -s "$lic" ]; then
  fail "$lic is missing or empty: the licence list must be generated"
else
  # the licence texts themselves: a permissive licence may name the GPL (libc++'s exception), never carry its text
  grep -n -i -m 3 -E 'GNU (LESSER |LIBRARY |AFFERO )?GENERAL PUBLIC LICENSE' "$lic" && fail "GPL, LGPL or AGPL licence text in $lic"
  grep -n -i -m 3 -E '^# *(ffmpeg|openh264|x264)([^a-z0-9_]|$)' "$lic" && fail "an H.264 or FFmpeg section in $lic"
fi

[ -s "$dir/args.gn" ] || fail "$dir/args.gn is missing"
grep -n -E '(rtc_use_h264|proprietary_codecs) *= *true' "$dir/args.gn" && fail "H.264 or proprietary codecs turned on in args.gn"

found=0
for lib in "$dir"/lib/*; do
  [ -f "$lib" ] || continue
  found=1
  # FFmpeg's own version and licence strings end up in any binary that links it
  grep -a -o -m 3 -E 'FFmpeg version|LGPL version|libavcodec license' "$lib" && fail "FFmpeg or LGPL strings in $lib"
  # symbol names sit as plain text in an ar/COFF archive's index, so no nm is needed (works on both OSes); unanchored, so
  # it also catches renamed ones (LK_av_*). Not "H264" or "H265": WebRTC's RTP code and, on Mac, its Objective-C factories
  # (Apple VideoToolbox, no codec code of ours; they fail to link without rtc_use_h265, #983) are built with no codec behind them.
  grep -a -o -m 3 -E '(avcodec_(open2|send_packet|receive_frame|alloc_context3)|av_(malloc|frame_alloc|packet_alloc)|WelsCreateSVCEncoder|WelsCreateDecoder|WelsDestroySVCEncoder)' "$lib" && fail "FFmpeg or OpenH264 symbols in $lib"
done
[ "$found" = 1 ] || fail "no library in $dir/lib"

[ "$bad" = 0 ] && echo "licence gate: $dir is clean"
exit $bad
