# Sock Shop shipping service (Rust).
#
# Build from the repository root (the build context must contain Cargo.toml):
#
#   docker build -f docker/shipping/Dockerfile -t weaveworksdemos/shipping .
#
# Behind a TLS-intercepting proxy, pass the proxy as the usual build args and the
# proxy CA as an optional BuildKit secret; neither is baked into the image:
#
#   docker build --build-arg HTTPS_PROXY=... --secret id=ca,src=/path/ca.crt ...

ARG RUST_VERSION=1.91
ARG DEBIAN_RELEASE=bookworm

FROM rust:${RUST_VERSION}-slim-${DEBIAN_RELEASE} AS build

# Tiny std-only `setcap` so the non-root binary can bind port 80 (as the Java
# image's java binary could) without needing distro packages.
COPY docker/shipping/setcap.rs /tmp/setcap.rs
RUN rustc -O -o /usr/local/bin/setcap-netbind /tmp/setcap.rs

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY examples ./examples
COPY tests ./tests

RUN --mount=type=secret,id=ca \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eu; \
    if [ -s /run/secrets/ca ]; then \
      export CARGO_HTTP_CAINFO=/run/secrets/ca SSL_CERT_FILE=/run/secrets/ca; \
    fi; \
    cargo build --release --locked --bin shipping; \
    install -m 0755 target/release/shipping /usr/local/bin/shipping; \
    setcap-netbind /usr/local/bin/shipping

FROM debian:${DEBIAN_RELEASE}-slim

# Same non-root identity as the Java image (myuser/mygroup, 10001:10001).
RUN groupadd --gid 10001 mygroup \
 && useradd --uid 10001 --gid mygroup --no-create-home --home-dir /nonexistent \
      --shell /usr/sbin/nologin myuser

COPY --from=build /usr/local/bin/shipping /usr/local/bin/shipping

ARG BUILD_DATE
ARG BUILD_VERSION
ARG COMMIT

LABEL org.label-schema.vendor="Weaveworks" \
  org.label-schema.build-date="${BUILD_DATE}" \
  org.label-schema.version="${BUILD_VERSION}" \
  org.label-schema.name="Socks Shop: Shipping" \
  org.label-schema.description="REST API for Shipping service" \
  org.label-schema.url="https://github.com/microservices-demo/shipping" \
  org.label-schema.vcs-url="github.com:microservices-demo/shipping.git" \
  org.label-schema.vcs-ref="${COMMIT}" \
  org.label-schema.schema-version="1.0"

ENV PORT=80

USER 10001:10001
EXPOSE 80
ENTRYPOINT ["/usr/local/bin/shipping"]
