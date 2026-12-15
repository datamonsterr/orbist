FROM debian:trixie-slim

ARG DEBIAN_FRONTEND=noninteractive

# Known product bug (N08): even --headless needs GUI libraries at startup.
RUN apt-get update && apt-get install -y --no-install-recommends \
        bash \
        ca-certificates \
        curl \
        gnupg \
        iproute2 \
        iptables \
        libxcb1 \
        libxkbcommon0 \
        libxkbcommon-x11-0 \
        libxcb-xkb1 \
        nftables \
        procps \
        python3 \
        iputils-ping \
    && mkdir -p --mode=0755 /usr/share/keyrings \
    && curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.noarmor.gpg \
        -o /usr/share/keyrings/tailscale-archive-keyring.gpg \
    && curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.tailscale-keyring.list \
        -o /etc/apt/sources.list.d/tailscale.list \
    && apt-get update && apt-get install -y --no-install-recommends \
        tailscale \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

RUN useradd -m -s /bin/bash orbist-test \
    && mkdir -p /home/orbist-test/.local/bin \
        /home/orbist-test/.config \
        /home/orbist-test/.local/share \
        /home/orbist-test/.local/state \
        /home/orbist-test/.cache \
        /var/run/tailscale \
        /var/lib/tailscale \
    && chown -R orbist-test:orbist-test /home/orbist-test

COPY entrypoint.sh /usr/local/bin/orbist-container-entrypoint.sh
RUN chmod 755 /usr/local/bin/orbist-container-entrypoint.sh

ENV PATH="/home/orbist-test/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

LABEL orbist-test="1"

ENTRYPOINT ["/usr/local/bin/orbist-container-entrypoint.sh"]
