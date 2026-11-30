#!/usr/bin/env bash
# Container test of the sandbox image and `pockymoe container-run`
# (docs/sandboxes.md). Builds the image from a local build, then checks that
#   1. the first boot binds the device (strict mode) and the keeper starts the
#      Supervisor, which reaches a stand-in relay;
#   2. a management restart into a release on the state volume (a simulated
#      update) restarts into that executable while the container keeps running;
#   3. a recreated container keeps the state, the update and the workspace;
#   4. an installed release older than the image's executable is not started.
#
#   containers/sandbox/test/run.sh [--binary FILE] [--web DIR] [--keep]
#
# Needs Docker and the environment image (containers/environment/README.md).
# Everything it creates is named pockymoe-sbx-test-* and removed at the end.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../../.." && pwd)"
binary="$REPO/target/debug/pockymoe" web="$REPO/apps/supervisor-web/dist" keep=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) binary="$2"; shift 2 ;;
    --web) web="$2"; shift 2 ;;
    --keep) keep=1; shift ;;
    *) sed -n '2,15p' "$0" >&2; exit 2 ;;
  esac
done
P=pockymoe-sbx-test
IMAGE="$P-image:local" RELAY="$P-relay" SANDBOX="$P-sandbox" STATE="$P-state" WORK="$P-work"
ENVIRONMENT_IMAGE="${POCKYMOE_ENVIRONMENT_IMAGE:-pockymoe-environment-api:2026-11-07}"
TOKEN="rcd_sbx_test_$(openssl rand -hex 12)"
ACCOUNT_KEY="$(openssl ecparam -genkey -name prime256v1 2>/dev/null | openssl ec -pubout -outform DER 2>/dev/null | base64 -w0 | tr '+/' '-_' | tr -d '=')"
SECRET="$(openssl rand 32 | base64 -w0 | tr '+/' '-_' | tr -d '=')"
RECORD="$(printf '{"sandboxId":"sbx_test","orgId":"org_test","revision":1}' | base64 -w0 | tr '+/' '-_' | tr -d '=')"
HOME_DIR=/pockymoe/state

remove() {
  docker rm -f "$SANDBOX" "$RELAY" >/dev/null 2>&1 || true
  docker volume rm "$STATE" "$WORK" >/dev/null 2>&1 || true
  docker image rm "$IMAGE" >/dev/null 2>&1 || true
}
fail() {
  echo "FAIL: $*" >&2
  docker logs --tail 60 "$SANDBOX" >&2 2>&1 || true
  docker exec "$RELAY" cat /tmp/relay.log >&2 2>/dev/null || true
  exit 1
}
step() { echo "== $*"; }
cleanup() { [[ -n "$keep" ]] || remove; }
trap cleanup EXIT
remove

docker image inspect "$ENVIRONMENT_IMAGE" >/dev/null 2>&1 || fail "build $ENVIRONMENT_IMAGE first (containers/environment/README.md)"
step "build $IMAGE from $binary"
"$REPO/containers/sandbox/build.sh" --binary "$binary" --web "$web" --tag "$IMAGE" \
  --environment-image "$ENVIRONMENT_IMAGE" >/dev/null 2>"${TMPDIR:-/tmp}/$P-build.log" \
  || { cat "${TMPDIR:-/tmp}/$P-build.log" >&2; fail "the image did not build"; }
VERSION="$(docker run --rm --network none --entrypoint pockymoe "$IMAGE" version)"

docker volume create "$STATE" >/dev/null
docker volume create "$WORK" >/dev/null
# The stand-in relay owns the network namespace the sandbox joins, so the
# relay and the Supervisor's port are both on the shared loopback.
docker run -d --name "$RELAY" --init --user 1000:1000 --cap-drop ALL \
  --security-opt no-new-privileges -v "$HERE:/test:ro" --entrypoint python3 \
  "$ENVIRONMENT_IMAGE" /test/fake-relay.py 18080 "$TOKEN" /tmp/relay.log >/dev/null

sandbox() {
  # As the provisioner's compose service (design §4.1), without its limits.
  docker run -d --name "$SANDBOX" --init --network "container:$RELAY" \
    --user 1000:1000 --cap-drop ALL --security-opt no-new-privileges --read-only \
    --tmpfs /tmp --pids-limit 512 \
    -v "$STATE:/pockymoe/state" -v "$WORK:/pockymoe/workspace" \
    -e POCKYMOE_RELAY_SERVER_URL=ws://127.0.0.1:18080 \
    -e POCKYMOE_RELAY_AGENT_TOKEN="$TOKEN" \
    -e POCKYMOE_ACCOUNT_KEY="$ACCOUNT_KEY" \
    -e POCKYMOE_SANDBOX_RECORD="$RECORD" \
    -e POCKYMOE_E2E_FAKE_RUNTIME=1 \
    "$@" "$IMAGE" >/dev/null
}
health() { docker exec "$RELAY" python3 /test/probe.py health 2>/dev/null; }
field() { python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' "$1" "$2"; }
# Waits for a healthy, relay-connected Supervisor other than process $1.
wait_online() {
  local not="${1:-}" h
  for _ in $(seq 1 120); do
    if h="$(health)" && [[ "$(field "$h" relayConnected)" == True ]] && [[ "$(field "$h" processId)" != "$not" ]]; then
      echo "$h"; return 0
    fi
    sleep 0.5
  done
  return 1
}
exe_of() { docker exec "$SANDBOX" readlink "/proc/$1/exe"; }
keeper() { docker inspect -f '{{.State.Pid}} {{.State.StartedAt}} {{.RestartCount}}' "$SANDBOX"; }

step "1. first boot binds the device and the keeper starts the Supervisor"
sandbox -e POCKYMOE_ENROLL_SECRET="$SECRET"
h="$(wait_online)" || fail "the Supervisor did not come online"
pid="$(field "$h" processId)"
[[ "$(field "$h" runningVersion)" == "$VERSION" ]] || fail "unexpected version: $h"
[[ "$(exe_of "$pid")" == /opt/pockymoe/bin/pockymoe ]] || fail "first boot did not run the baked executable"
docker exec "$SANDBOX" env -u POCKYMOE_ENROLL_SECRET pockymoe bind --status | grep -q 'Strict mode: on' || fail "the device is not bound in strict mode"
docker exec "$SANDBOX" sh -c "tr '\\0' '\\n' < /proc/$pid/environ" | grep -q '^POCKYMOE_ENROLL_SECRET=' \
  && fail "the enrolment secret reached the Supervisor's environment"
docker exec "$SANDBOX" sh -c "tr '\\0' '\\n' < /proc/$pid/environ" | grep -qx 'POCKYMOE_MANAGED_SERVICE=container' \
  || fail "the Supervisor does not know its container service kind"
docker exec "$SANDBOX" test -f "$HOME_DIR/.remote-codex/sandbox-record.pending.json" || fail "the sandbox record was not kept"
docker exec "$RELAY" grep -q '"event": "tunnel"' /tmp/relay.log || fail "the relay saw no authorized tunnel"
docker exec "$SANDBOX" touch /opt/pockymoe/x 2>/dev/null && fail "the root filesystem is writable"
[[ "$(docker exec "$SANDBOX" npm config get prefix)" == "$HOME_DIR/.local" ]] || fail "npm -g does not install under HOME"
docker exec "$SANDBOX" sh -c 'touch /tmp/w "$HOME/w" /pockymoe/workspace/w && rm /tmp/w "$HOME/w" /pockymoe/workspace/w' \
  || fail "HOME, the workspace or /tmp is not writable"
docker exec "$SANDBOX" sh -c 'echo kept > /pockymoe/workspace/marker'
fingerprint="$(docker exec "$SANDBOX" pockymoe relay-fingerprint --database "$HOME_DIR/.remote-codex/relay-supervisor.sqlite")"
before="$(keeper)"
echo "   pid $pid, $(exe_of "$pid"), strict, fingerprint kept"

step "2. a simulated update restarts into the release on the state volume"
# Install the image's executable as release $VERSION on the state volume, as
# a completed download would, then ask the management API to restart into it.
docker exec "$SANDBOX" sh -euc '
  root=$HOME/.local/share/remote-codex/native; release=$root/releases/'"$VERSION"'
  mkdir -p "$release"; cp /opt/pockymoe/bin/pockymoe "$release/remote-codex"; cp -R /opt/pockymoe/web "$release/web"
  printf "{\"version\":\"%s\",\"executable\":\"%s\",\"webDist\":\"%s\"}" '"$VERSION"' "$release/remote-codex" "$release/web" > "$release/installed.json"
  cp "$release/installed.json" "$root/current.json"'
config="$(docker exec "$SANDBOX" cat "$HOME_DIR/.remote-codex/relay-supervisor.json")"
status="$(docker exec "$RELAY" python3 /test/probe.py manage restart "$config")" || fail "management restart was refused"
python3 -c 'import json,sys; j=json.loads(sys.argv[1]); assert j["canRestart"] and j["job"]["phase"] in ("scheduled", "preparing"), j' "$status" \
  || fail "unexpected management answer: $status"
h="$(wait_online "$pid")" || fail "the Supervisor did not come back after the restart"
new="$(field "$h" processId)"
[[ "$(exe_of "$new")" == "$HOME_DIR/.local/share/remote-codex/native/releases/$VERSION/remote-codex" ]] \
  || fail "the keeper did not start the updated release: $(exe_of "$new")"
for _ in $(seq 1 40); do
  job="$(docker exec "$SANDBOX" cat "$HOME_DIR/.remote-codex/updates/supervisor-update.json")"
  [[ "$(field "$job" phase)" == completed ]] && break
  sleep 0.5
done
[[ "$(field "$job" phase)" == completed ]] || fail "the update job did not complete: $job"
docker exec "$SANDBOX" test ! -e "$HOME_DIR/.remote-codex/updates/supervisor-update.lock" || fail "the update lock was left behind"
[[ "$(keeper)" == "$before" ]] || fail "the container restarted during the update ($before -> $(keeper))"
docker logs "$SANDBOX" 2>&1 | grep -q 'an update holds the Supervisor' || fail "the keeper did not hold the restart for the update"
echo "   pid $pid -> $new, $(exe_of "$new"), container unchanged"

step "3. a recreated container keeps the state, the update and the workspace"
docker rm -f "$SANDBOX" >/dev/null
# The provisioner removes the secret from the environment after enrolment.
sandbox
h="$(wait_online)" || fail "the recreated Supervisor did not come online"
pid="$(field "$h" processId)"
[[ "$(exe_of "$pid")" == "$HOME_DIR/.local/share/remote-codex/native/releases/$VERSION/remote-codex" ]] \
  || fail "the recreated container lost the update: $(exe_of "$pid")"
[[ "$(docker exec "$SANDBOX" pockymoe relay-fingerprint --database "$HOME_DIR/.remote-codex/relay-supervisor.sqlite")" == "$fingerprint" ]] \
  || fail "the device identity changed"
docker exec "$SANDBOX" env -u POCKYMOE_ENROLL_SECRET pockymoe bind --status | grep -q 'Strict mode: on' || fail "the binding was lost"
[[ "$(docker exec "$SANDBOX" cat /pockymoe/workspace/marker)" == kept ]] || fail "the workspace was lost"
echo "   same identity and binding, updated release, workspace kept"

step "4. a release older than the image's executable is not started"
docker exec "$SANDBOX" python3 -c '
import json, pathlib
current = pathlib.Path.home() / ".local/share/remote-codex/native/current.json"
current.write_text(json.dumps(dict(json.loads(current.read_text()), version="0.0.1")))'
docker restart "$SANDBOX" >/dev/null
h="$(wait_online)" || fail "the Supervisor did not come online after the restart"
pid="$(field "$h" processId)"
[[ "$(exe_of "$pid")" == /opt/pockymoe/bin/pockymoe ]] || fail "an older release was started: $(exe_of "$pid")"
echo "   started the baked executable"

echo "PASS: sandbox image $VERSION"
