# Multi-stage build: compile Rust shipping service, run on port 80.
FROM rust:1.83-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY tests ./tests

# Build release binary (fetch deps first for better layer caching when lock exists)
RUN cargo build --release --bin shipping

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r -g 10001 shipping \
    && useradd -r -u 10001 -g shipping shipping

WORKDIR /app
COPY --from=builder /app/target/release/shipping /app/shipping

ARG BUILD_DATE
ARG BUILD_VERSION
ARG COMMIT

LABEL org.label-schema.vendor="Weaveworks" \
  org.label-schema.build-date="${BUILD_DATE}" \
  org.label-schema.version="${BUILD_VERSION}" \
  org.label-schema.name="Socks Shop: Shipping" \
  org.label-schema.description="REST API for Shipping service (Rust)" \
  org.label-schema.url="https://github.com/microservices-demo/shipping" \
  org.label-schema.vcs-url="github.com:microservices-demo/shipping.git" \
  org.label-schema.vcs-ref="${COMMIT}" \
  org.label-schema.schema-version="1.0"

USER 10001
EXPOSE 80

# Match former Java ENTRYPOINT `--port=80`; JAVA_OPTS tolerated/ignored by the binary.
ENV JAVA_OPTS=""
ENTRYPOINT ["/app/shipping", "--port=80"]
