FROM docker.io/library/rust:1.100-slim-bookworm AS builder

ARG CARGO_BUILD_JOBS=2
ENV CARGO_INCREMENTAL=0 \
    CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}

WORKDIR /build

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY migrations ./migrations
COPY src ./src

RUN cargo build --release --locked --bin lolz-bot

FROM docker.io/library/debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 lolz-bot \
    && useradd --system --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin lolz-bot \
    && mkdir -p /data \
    && chown 10001:10001 /data

COPY --from=builder /build/target/release/lolz-bot /usr/local/bin/lolz-bot

USER 10001:10001
WORKDIR /data
ENV DB_PATH=/data/lolz-bot.db

ENTRYPOINT ["/usr/local/bin/lolz-bot"]
CMD ["serve"]
