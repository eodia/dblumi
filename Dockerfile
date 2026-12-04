# syntax=docker/dockerfile:1
# ============================================================
# Stage 1: build the web app
# ============================================================
FROM node:22-bookworm-slim AS web-builder

RUN corepack enable && corepack prepare pnpm@9.15.0 --activate

WORKDIR /build

COPY package.json pnpm-workspace.yaml pnpm-lock.yaml* ./
COPY src/shared/package.json ./src/shared/
COPY src/web/package.json ./src/web/

RUN pnpm install --frozen-lockfile

COPY src/shared ./src/shared
COPY src/web ./src/web
COPY tsconfig.json ./

RUN pnpm --filter @dblumi/shared build
RUN pnpm --filter @dblumi/web build
# Output: src/web/dist/

# ============================================================
# Stage 2: Oracle Instant Client (Basic Light), for the Oracle driver.
# 21.x, not 23.x: it still reaches Oracle Database 12.1 and later, like the
# node-oracledb Thin mode of dblumi ≤ 0.2 (23.x needs 19c+).
# ============================================================
FROM debian:bookworm-slim AS instantclient

ARG INSTANT_CLIENT_VERSION=21.19.0.0.0

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl unzip \
 && rm -rf /var/lib/apt/lists/*

RUN set -e; \
    dir="$(echo "$INSTANT_CLIENT_VERSION" | awk -F. '{ printf "%s%s00", $1, $2 }')0"; \
    curl -fsSL -o /tmp/ic.zip \
      "https://download.oracle.com/otn_software/linux/instantclient/${dir}/instantclient-basiclite-linux.x64-${INSTANT_CLIENT_VERSION}dbru.zip"; \
    unzip -q /tmp/ic.zip -d /opt/oracle; \
    mv /opt/oracle/instantclient_* /opt/oracle/instantclient; \
    cd /opt/oracle/instantclient; \
    if [ ! -e libclntsh.so ]; then ln -s "$(ls libclntsh.so.* | sort -V | tail -n 1)" libclntsh.so; fi; \
    rm /tmp/ic.zip

# ============================================================
# Stage 3: build the server
# ============================================================
FROM rust:1-bookworm AS server-builder

COPY --from=instantclient /opt/oracle/instantclient /opt/oracle/instantclient
ENV RUSTFLAGS="-L native=/opt/oracle/instantclient"

WORKDIR /build
COPY src/server ./

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --locked -p dblumi-server --features oracle \
 && cp target/release/dblumi-server /usr/local/bin/dblumi-server

# ============================================================
# Stage 4: production image
# ============================================================
FROM debian:bookworm-slim AS runner

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libaio1 openssh-client \
 && rm -rf /var/lib/apt/lists/*

COPY --from=instantclient /opt/oracle/instantclient /opt/oracle/instantclient
RUN echo /opt/oracle/instantclient > /etc/ld.so.conf.d/oracle-instantclient.conf && ldconfig

WORKDIR /app

ENV NODE_ENV=production \
    DBLUMI_PUBLIC_DIR=/app/public

COPY --from=server-builder /usr/local/bin/dblumi-server /usr/local/bin/dblumi-server
COPY --from=web-builder /build/src/web/dist ./public

VOLUME ["/data"]

EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
  CMD ["dblumi-server", "healthcheck"]

CMD ["dblumi-server"]
