# Lasercraft's desktop window in a browser. See docker/README.md.
FROM docker.io/library/rust:1.100.1-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev \
    libfontconfig-dev libfreetype-dev libwayland-dev
WORKDIR /src
# Not `COPY . .`: a change to these container files would compile it all again.
COPY Cargo.toml Cargo.lock build.rs rust-toolchain.toml ./
COPY assets assets
COPY benches benches
COPY crates crates
COPY simulator simulator
COPY src src
COPY tests tests
COPY verification verification
COPY xtask xtask
ENV CARGO_TARGET_DIR=/build CARGO_INCREMENTAL=0
# One step, so that the layer keeps the programs and not 3 GB of build output.
RUN cargo build --release --locked -p lasercraft -p lasercraft-simulator --bins \
    && install -Dm755 -t /out /build/release/lasercraft \
        /build/release/lasercraft-cli /build/release/lasercraft-mcp \
        /build/release/lasercraft-simulator \
    && rm -rf /build /usr/local/cargo/registry

FROM docker.io/library/debian:trixie-slim AS simulator
RUN apt-get update && apt-get install -y --no-install-recommends \
    libxkbcommon0 libxkbcommon-x11-0 libxcb1 libfontconfig1 libfreetype6 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/lasercraft-simulator /usr/local/bin/
USER 1000:1000
WORKDIR /tmp
# --output needs a new folder on every start.
CMD ["sh", "-c", "exec lasercraft-simulator --cli --address \"$(hostname -i)\" --output \"$(mktemp -u /tmp/simulator-XXXXXX)\""]

FROM docker.io/library/debian:trixie-slim AS app
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates tini dbus dbus-x11 openbox \
    tigervnc-standalone-server x11-xkb-utils novnc websockify caddy \
    xdg-desktop-portal xdg-desktop-portal-gtk \
    libvulkan1 mesa-vulkan-drivers \
    libxkbcommon0 libxkbcommon-x11-0 libxcb1 libfontconfig1 libfreetype6 \
    fonts-noto-core \
    && rm -rf /var/lib/apt/lists/*
COPY docker/openbox.xml docker/Caddyfile /etc/lasercraft/
COPY docker/novnc.json /usr/share/novnc/defaults.json
COPY --chmod=755 docker/start.sh /usr/local/bin/lasercraft-web
RUN useradd --uid 1000 --home-dir /data --no-create-home lasercraft \
    && install -d -o 1000 -g 1000 /data /projects
COPY --from=build /out/lasercraft /out/lasercraft-cli /out/lasercraft-mcp /usr/local/bin/
USER 1000:1000
ENV HOME=/data
WORKDIR /projects
EXPOSE 6080
ENTRYPOINT ["tini", "-g", "--", "lasercraft-web"]
