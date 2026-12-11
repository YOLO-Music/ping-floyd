# Ubuntu 24.04 desktop-less box that runs the Ping Floyd AppImage on a virtual display.
ARG PLATFORM=linux/amd64
FROM --platform=$PLATFORM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
# zlib1g-dev: the arm64 AppImage launcher links libz.so (x86_64 doesn't need it)
RUN apt-get update && apt-get install -y --no-install-recommends \
      libnss3 libatk1.0-0t64 libatk-bridge2.0-0t64 libcups2t64 libdrm2 libgtk-3-0t64 libgbm1 \
      libasound2t64 libxss1 libxshmfence1 libxkbcommon0 libxcomposite1 libxdamage1 libxrandr2 \
      zlib1g-dev xvfb xauth socat dbus-x11 ca-certificates fonts-dejavu-core x11-apps \
    && rm -rf /var/lib/apt/lists/*
COPY app.AppImage /opt/PingFloyd.AppImage
COPY run.sh /run.sh
RUN chmod +x /opt/PingFloyd.AppImage /run.sh
CMD ["/run.sh"]
