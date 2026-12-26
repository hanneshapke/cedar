# cedar-share, the service behind the website's share page. Build from the repository root:
#   docker build --platform linux/amd64 -f share/Dockerfile -t cedar-share .
# Run one instance, with SHARE_DB on a volume that outlives the container (share/README.md).
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY contrib-schema ./contrib-schema
COPY contrib ./contrib
COPY share ./share
COPY pairing ./pairing
COPY llama ./llama
COPY voice ./voice
COPY vault ./vault
COPY egress ./egress
COPY image ./image
COPY chat ./chat
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release -p cedar-share --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/cedar-share /usr/local/bin/cedar-share
RUN mkdir /data && chown 65534:65534 /data
USER 65534:65534
ENV RUST_LOG=info SHARE_DB=/data/cedar-share.db
VOLUME /data
ENTRYPOINT ["/usr/local/bin/cedar-share"]
