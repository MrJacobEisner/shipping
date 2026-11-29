#!/usr/bin/env bash
# Simple load test against a running shipping service.
# Usage: ./scripts/load_test.sh [BASE_URL] [REQUESTS] [CONCURRENCY]
set -euo pipefail

BASE_URL="${1:-http://127.0.0.1:8080}"
REQUESTS="${2:-200}"
CONCURRENCY="${3:-20}"
OUT="${LOAD_TEST_OUT:-/opt/cursor/artifacts/shipping-load-test.txt}"

mkdir -p "$(dirname "$OUT")"

echo "Shipping service load test" | tee "$OUT"
echo "==========================" | tee -a "$OUT"
echo "target:      $BASE_URL" | tee -a "$OUT"
echo "requests:    $REQUESTS" | tee -a "$OUT"
echo "concurrency: $CONCURRENCY" | tee -a "$OUT"
echo "started:     $(date -u +%Y-%m-%dT%H:%M:%SZ)" | tee -a "$OUT"
echo | tee -a "$OUT"

# Warm-up / health
echo "--- health ---" | tee -a "$OUT"
curl -sS -w "\nHTTP %{http_code} time_total=%{time_total}\n" "$BASE_URL/health" | tee -a "$OUT"
echo | tee -a "$OUT"

TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

# Parallel POST /shipping workers
per_worker=$((REQUESTS / CONCURRENCY))
remainder=$((REQUESTS % CONCURRENCY))

echo "--- POST /shipping ($REQUESTS requests, $CONCURRENCY workers) ---" | tee -a "$OUT"
start_ns=$(date +%s%N)

for i in $(seq 1 "$CONCURRENCY"); do
  n=$per_worker
  if [[ $i -le $remainder ]]; then
    n=$((n + 1))
  fi
  (
    ok=0
    fail=0
    for j in $(seq 1 "$n"); do
      code=$(curl -sS -o /dev/null -w "%{http_code}" \
        -X POST "$BASE_URL/shipping" \
        -H 'Content-Type: application/json' \
        -d "{\"name\":\"load-$i-$j\"}" || echo "000")
      if [[ "$code" == "201" ]]; then
        ok=$((ok + 1))
      else
        fail=$((fail + 1))
      fi
    done
    echo "$ok $fail" > "$TMPDIR/w$i"
  ) &
done
wait

end_ns=$(date +%s%N)
elapsed_ms=$(( (end_ns - start_ns) / 1000000 ))
elapsed_s=$(awk "BEGIN { printf \"%.3f\", $elapsed_ms/1000 }")

total_ok=0
total_fail=0
for f in "$TMPDIR"/w*; do
  read -r ok fail < "$f"
  total_ok=$((total_ok + ok))
  total_fail=$((total_fail + fail))
done

rps=$(awk "BEGIN { if ($elapsed_s+0 > 0) printf \"%.1f\", $REQUESTS/$elapsed_s; else print \"inf\" }")

{
  echo "ok:          $total_ok"
  echo "fail:        $total_fail"
  echo "elapsed_s:   $elapsed_s"
  echo "throughput:  $rps req/s"
} | tee -a "$OUT"

echo | tee -a "$OUT"
echo "--- GET /shipping ---" | tee -a "$OUT"
curl -sS -w "\nHTTP %{http_code} time_total=%{time_total}\n" "$BASE_URL/shipping" | tee -a "$OUT"
echo | tee -a "$OUT"
echo "--- GET /metrics (sample) ---" | tee -a "$OUT"
# Avoid SIGPIPE under `set -o pipefail` when truncating metrics output.
metrics_sample=$(curl -sS "$BASE_URL/metrics" || true)
printf '%s\n' "$metrics_sample" | sed -n '1,30p' | tee -a "$OUT"
echo | tee -a "$OUT"
echo "finished:    $(date -u +%Y-%m-%dT%H:%M:%SZ)" | tee -a "$OUT"

if [[ "$total_fail" -gt 0 ]]; then
  echo "LOAD TEST HAD FAILURES" | tee -a "$OUT"
  exit 1
fi
echo "LOAD TEST OK" | tee -a "$OUT"
