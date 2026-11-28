#!/usr/bin/env bash
# Exercise the container image with an empty task directory.
set -euo pipefail
image=${1:?usage: smoke-image.sh IMAGE [PORT]}
listen_port=${2:-3000}

container=$(docker run --detach --env PORT="$listen_port" --publish "127.0.0.1::$listen_port" "$image")
trap 'docker rm --force --volumes "$container" >/dev/null' EXIT
port=$(docker port "$container" "$listen_port/tcp")
base="http://$port"

for attempt in {1..40}; do
  if curl --fail --silent "$base/healthz" >/dev/null; then
    break
  fi
  if [[ "$attempt" == 40 ]]; then
    docker logs "$container"
    exit 1
  fi
  sleep 0.5
done

test "$(curl --fail --silent "$base/healthz")" = "ok"
test "$(curl --silent --output /dev/null --write-out '%{http_code}' "$base/")" = "404"

init_headers=$(mktemp)
trap 'rm -f "$init_headers"; docker rm --force --volumes "$container" >/dev/null' EXIT
curl --fail --silent --dump-header "$init_headers" \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}' \
  "$base/mcp" >/dev/null
session=$(awk 'tolower($1)=="mcp-session-id:"{gsub(/\r/,"",$2); print $2}' "$init_headers")
test -n "$session"

tools=$(curl --fail --silent \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -H "Mcp-Session-Id: $session" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  "$base/mcp")
echo "$tools" | grep -q '"task_search"'
echo "$tools" | grep -q '"task_append"'

docker exec "$container" sh -c 'test "$(id -u)" != 0 && test -d /app/data/tasks/ready && test -w /app/data/tasks/ready && test ! -e /app/client'
echo "smoke-image passed"
