FROM rust:1.90-bookworm AS build
WORKDIR /service
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=secret,id=build_ca \
    if [ -s /run/secrets/build_ca ]; then export CARGO_HTTP_CAINFO=/run/secrets/build_ca; fi; \
    cargo build --locked --release

FROM debian:bookworm-slim
ARG BUILD_DATE
ARG BUILD_VERSION
ARG COMMIT
LABEL org.opencontainers.image.title="Sock Shop Shipping" \
      org.opencontainers.image.description="HTTP API and RabbitMQ publisher for Sock Shop shipping" \
      org.opencontainers.image.source="https://github.com/MrJacobEisner/shipping" \
      org.opencontainers.image.created="${BUILD_DATE}" \
      org.opencontainers.image.version="${BUILD_VERSION}" \
      org.opencontainers.image.revision="${COMMIT}"
COPY --from=build /service/target/release/shipping /usr/local/bin/shipping
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
ENV PORT=80
EXPOSE 80
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/shipping"]
