FROM rust:1-slim-bookworm AS build
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY apps/proxy ./apps/proxy
RUN cargo build --release --manifest-path apps/proxy/Cargo.toml

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 && rm -rf /var/lib/apt/lists/* && useradd --system --uid 10001 --home-dir /data --no-create-home manabus && mkdir -p /data && chown manabus:manabus /data
COPY --from=build /app/apps/proxy/target/release/manabus-proxy /usr/local/bin/manabus-proxy
USER manabus
EXPOSE 8080
CMD ["manabus-proxy"]
