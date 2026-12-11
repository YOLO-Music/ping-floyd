#!/bin/sh
# Build and start the Linux test container from the AppImage in dist/.
# Usage: scripts/linux-docker/start.sh [x86_64|arm64]   then: node scripts/linux-docker/call.js
set -e
cd "$(dirname "$0")"
ARCH=${1:-x86_64}
[ "$ARCH" = arm64 ] && PLATFORM=linux/arm64 || PLATFORM=linux/amd64
# newest build only: dist/ keeps old versions around
cp "$(ls -t ../../dist/PingFloyd-*-linux-"$ARCH".AppImage | head -1)" ./app.AppImage
docker build --platform "$PLATFORM" --build-arg PLATFORM="$PLATFORM" -t pingfloyd-linux-"$ARCH" .
docker rm -f pf-linux >/dev/null 2>&1 || true
docker run -d --name pf-linux --platform "$PLATFORM" --shm-size=1g -p 9305:9305 pingfloyd-linux-"$ARCH"
echo "started; stop with: docker rm -f pf-linux"
