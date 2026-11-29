FROM rust:1-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release -j2

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends libcap2-bin ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 shipping \
    && useradd --uid 10001 --gid 10001 --no-create-home shipping
COPY --from=build /build/target/release/shipping /usr/local/bin/shipping
RUN setcap cap_net_bind_service=+ep /usr/local/bin/shipping
USER 10001:10001
EXPOSE 80
ENTRYPOINT ["/usr/local/bin/shipping"]
