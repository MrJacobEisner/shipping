#!/bin/sh
# Usage: post-shipments.sh <base-url> <bodies-file>; prints "status body" per request.
while IFS= read -r line; do
  [ -z "$line" ] && continue
  curl -s -o /tmp/shipping-rs-resp -w '%{http_code} ' -H 'Content-Type: application/json' -d "$line" "$1/shipping"
  cat /tmp/shipping-rs-resp; echo
done < "$2"
