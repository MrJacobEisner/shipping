# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS build
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
WORKDIR /src
RUN apt-get update \
 && apt-get install -y --no-install-recommends libcap2-bin \
 && rm -rf /var/lib/apt/lists/*

# Build dependencies in their own layer so source edits do not refetch/rebuild them.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src examples \
 && echo 'fn main() {}' > src/main.rs \
 && touch src/lib.rs \
 && echo 'fn main() {}' > examples/dump_queue.rs \
 && cargo build --release --locked --bin shipping \
 && rm -rf src examples

COPY src ./src
COPY examples ./examples
RUN touch src/main.rs src/lib.rs \
 && cargo build --release --locked --bin shipping \
 && cp target/release/shipping /shipping \
 && setcap cap_net_bind_service=+ep /shipping

FROM debian:bookworm-slim
ARG BUILD_DATE
ARG BUILD_VERSION
ARG COMMIT
LABEL org.label-schema.name="Socks Shop: Shipping" \
      org.label-schema.description="REST API for Shipping service (Rust)" \
      org.label-schema.build-date="${BUILD_DATE}" \
      org.label-schema.version="${BUILD_VERSION}" \
      org.label-schema.vcs-ref="${COMMIT}" \
      org.label-schema.schema-version="1.0"

# The file capability lets the non-root user bind :80 when the container runs
# with cap_drop: all + cap_add: NET_BIND_SERVICE; COPY keeps the xattr.
COPY --from=build /shipping /usr/local/bin/shipping
RUN groupadd --gid 10001 shipping \
 && useradd --uid 10001 --gid shipping --no-create-home --shell /usr/sbin/nologin shipping

USER 10001:10001
ENV PORT=80 RUST_LOG=info
EXPOSE 80
ENTRYPOINT ["/usr/local/bin/shipping"]
