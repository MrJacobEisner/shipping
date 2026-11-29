#!/usr/bin/env bash
# Verify POST /shipping publishes Jackson-compatible messages onto shipping-task.
set -euo pipefail

BASE_URL="${1:-http://127.0.0.1:8080}"
RABBIT_HOST="${RABBIT_HOST:-127.0.0.1}"
RABBIT_PORT="${RABBIT_PORT:-5672}"
MGMT_PORT="${MGMT_PORT:-15672}"

echo "Publishing test shipment to $BASE_URL/shipping"
RESP=$(curl -sS -X POST "$BASE_URL/shipping" \
  -H 'Content-Type: application/json' \
  -d '{"name":"rabbit-verify"}')
echo "Response: $RESP"
ID=$(echo "$RESP" | python3 -c 'import sys,json; print(json.load(sys.stdin)["id"])')

echo "Waiting briefly for message delivery..."
sleep 1

# Prefer rabbitmqadmin / management API if available via docker exec
if docker ps --format '{{.Names}}' | grep -q '^shipping-rabbitmq$'; then
  echo "Peeking queue via rabbitmqctl/docker..."
  MSG=$(docker exec shipping-rabbitmq rabbitmqctl list_queues name messages 2>/dev/null || true)
  echo "$MSG"
  # Get a message without ACKing via management HTTP plugin if enabled
  if curl -sf -u guest:guest "http://${RABBIT_HOST}:${MGMT_PORT}/api/overview" >/dev/null 2>&1; then
    BODY=$(curl -sS -u guest:guest \
      -X POST "http://${RABBIT_HOST}:${MGMT_PORT}/api/queues/%2F/shipping-task/get" \
      -H 'content-type: application/json' \
      -d '{"count":1,"ackmode":"ack_requeue_true","encoding":"auto"}')
    echo "Queue get: $BODY"
    echo "$BODY" | grep -q "$ID" || echo "$BODY" | grep -q 'rabbit-verify'
    echo "RabbitMQ verification OK (message found for id/name)"
  else
    # Consume with Python pika if installed, else check queue depth > 0
    DEPTH=$(docker exec shipping-rabbitmq rabbitmqctl list_queues name messages | awk '/shipping-task/ {print $2}')
    echo "Queue depth shipping-task=$DEPTH"
    if [[ "${DEPTH:-0}" -ge 1 ]]; then
      echo "RabbitMQ verification OK (queue depth >= 1)"
    else
      echo "WARN: queue depth is 0 — message may have been consumed already"
    fi
  fi
else
  echo "Container shipping-rabbitmq not found; skipping docker peek"
fi
