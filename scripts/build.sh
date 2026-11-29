#!/usr/bin/env bash
set -eu

: "${GROUP:?Set the image registry namespace with GROUP}"
: "${COMMIT:?Set the image tag with COMMIT}"

repo_root=$(cd "$(dirname "$0")/.." && pwd)
docker build \
  --build-arg "BUILD_VERSION=${BUILD_VERSION:-0.4.8}" \
  --build-arg "BUILD_DATE=$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --build-arg "COMMIT=$COMMIT" \
  --file "$repo_root/docker/shipping/Dockerfile" \
  --tag "$GROUP/shipping:$COMMIT" \
  "$repo_root"
