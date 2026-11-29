#!/usr/bin/env bash

set -ev

if [[ -z "${GROUP:-}" ]] ; then
    echo "Cannot find GROUP env var"
    exit 1
fi

if [[ -z "${COMMIT:-}" ]] ; then
    echo "Cannot find COMMIT env var"
    exit 1
fi

DOCKER_CMD="${DOCKER_CMD:-docker}"
REPO=${GROUP}/shipping

echo "Pushing ${REPO}:${COMMIT}"
$DOCKER_CMD push "${REPO}:${COMMIT}"
