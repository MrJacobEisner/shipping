# syntax=docker/dockerfile:1

FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /usr/src/shipping
# Cache dependencies separately from the application sources.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src
COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM alpine:3.20
ENV SERVICE_USER=myuser \
    SERVICE_UID=10001 \
    SERVICE_GROUP=mygroup \
    SERVICE_GID=10001
COPY --from=build /usr/src/shipping/target/release/shipping /usr/local/bin/shipping
# Bind port 80 as a non-root user (the compose file drops all caps except NET_BIND_SERVICE).
RUN addgroup -g ${SERVICE_GID} ${SERVICE_GROUP} \
    && adduser -D -H -u ${SERVICE_UID} -G ${SERVICE_GROUP} ${SERVICE_USER} \
    && apk add --no-cache --virtual .setcap libcap \
    && setcap cap_net_bind_service=+ep /usr/local/bin/shipping \
    && apk del .setcap

USER ${SERVICE_USER}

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

EXPOSE 80
ENTRYPOINT ["/usr/local/bin/shipping", "--port=80"]
