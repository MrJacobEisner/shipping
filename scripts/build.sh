#!/usr/bin/env bash
#
# Build the shipping Docker image(s): one image per directory under docker/.
#
#   GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
#
# Optional:
#   DOCKER_CMD          docker binary to use (default: docker; "sudo docker" on Linux if
#                       the current user cannot reach the daemon)
#   DOCKER_BUILD_ARGS   extra arguments for `docker build`, e.g. proxy/CA settings:
#                       "--network host --build-arg HTTPS_PROXY=... --secret id=ca,src=ca.crt"

set -euo pipefail

export BUILD_VERSION="${BUILD_VERSION:-0.5.0}"
export BUILD_DATE=$(date +%Y-%m-%dT%T%z)

SCRIPT_DIR=$(dirname "$0")

if [[ -z "${GROUP:-}" ]] ; then
    echo "Cannot find GROUP env var"
    exit 1
fi

if [[ -z "${COMMIT:-}" ]] ; then
    echo "Cannot find COMMIT env var"
    exit 1
fi

if [[ -z "${DOCKER_CMD:-}" ]]; then
    if docker info >/dev/null 2>&1; then
        DOCKER_CMD=docker
    else
        DOCKER_CMD="sudo docker"
    fi
fi

CODE_DIR=$(cd "$SCRIPT_DIR/.."; pwd)
echo "$CODE_DIR"

# The Rust build happens inside the multi-stage Dockerfile; the build context is
# the repository root so Cargo.toml/Cargo.lock/src are available.
for m in "$CODE_DIR"/docker/*/; do
    REPO=${GROUP}/$(basename "$m")
    # shellcheck disable=SC2086
    DOCKER_BUILDKIT=1 $DOCKER_CMD build \
      ${DOCKER_BUILD_ARGS:-} \
      --build-arg BUILD_VERSION="$BUILD_VERSION" \
      --build-arg BUILD_DATE="$BUILD_DATE" \
      --build-arg COMMIT="$COMMIT" \
      -f "$m/Dockerfile" \
      -t "${REPO}:${COMMIT}" "$CODE_DIR"
done
