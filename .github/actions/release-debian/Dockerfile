ARG BASE=debian:11
FROM ${BASE}
RUN sed -i "s/deb.debian.org/archive.debian.org/g; /bullseye-updates/d" /etc/apt/sources.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends build-essential ca-certificates cmake pkg-config \
        libfontconfig-dev libfreetype-dev libwayland-dev libx11-xcb-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    && rm -rf /var/lib/apt/lists/*
