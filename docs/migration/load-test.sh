#!/bin/sh
# Usage: load-test.sh <label> <base-url> <container> <outdir>
# 50 connections, 30 s per endpoint, after a warm-up run (JIT warm-up for Java).
set -u
L=$1; U=$2; C=$3; O=$4
OHA=${OHA:-oha}
BODY='{"id":"6b0b7425166c11000708ebb9","name":"57a98d98e4b00679b4a830b2"}'
mkdir -p "$O"
$OHA -z 10s -c 50 --no-tui -m POST -H 'Content-Type: application/json' -d "$BODY" "$U/shipping" > /dev/null
$OHA -z 5s -c 50 --no-tui "$U/health" > /dev/null
( sleep 15; sudo docker stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}' "$C" > "$O/$L-stats-post.txt" ) &
$OHA -z 30s -c 50 --no-tui -m POST -H 'Content-Type: application/json' -d "$BODY" "$U/shipping" > "$O/$L-post.txt"
wait
( sleep 15; sudo docker stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}' "$C" > "$O/$L-stats-health.txt" ) &
$OHA -z 30s -c 50 --no-tui "$U/health" > "$O/$L-health.txt"
wait
sleep 5
sudo docker stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}' "$C" > "$O/$L-stats-after.txt"
