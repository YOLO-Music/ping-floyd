#!/bin/sh
# Runs inside the container. DevTools ends up on port 9305 (socat forwards it out of the container).
# Test-env only: Rosetta/qemu binfmt rules don't match the AppImage magic in ELF padding bytes 8-10,
# so blank them. Real Linux machines run the file natively and don't care either way.
printf '\000\000\000' | dd of=/opt/PingFloyd.AppImage bs=1 seek=8 conv=notrunc 2>/dev/null
Xvfb :99 -screen 0 1600x900x24 >/tmp/xvfb.log 2>&1 &
export DISPLAY=:99
sleep 1
xclock -geometry 400x400+600+250 >/dev/null 2>&1 &   # something moving on screen to share
socat TCP-LISTEN:9305,fork,reuseaddr TCP:127.0.0.1:9304 &
# containers have no FUSE (extract-and-run) and no user namespaces (--no-sandbox)
exec dbus-launch /opt/PingFloyd.AppImage --appimage-extract-and-run --no-sandbox \
  --remote-debugging-port=9304 --use-fake-ui-for-media-stream --use-fake-device-for-media-stream --mute-audio
