#!/usr/bin/env bash
# Build the sandbox image from one Linux x64 runtime executable and its Web
# bundle (docs/sandboxes.md).
#
#   build.sh --binary FILE --web DIR|ZIP --tag TAG [--environment-image IMAGE]
#
# The release workflow passes the assets of the published release after
# checking them against its SHA256SUMS; the container test passes a local build.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
binary="" web="" tag="" environment="pockymoe-environment-api:2026-11-07"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) binary="$2"; shift 2 ;;
    --web) web="$2"; shift 2 ;;
    --tag) tag="$2"; shift 2 ;;
    --environment-image) environment="$2"; shift 2 ;;
    *) sed -n '2,8p' "$0" >&2; exit 2 ;;
  esac
done
[[ -n "$binary" && -n "$web" && -n "$tag" ]] || { sed -n '2,8p' "$0" >&2; exit 2; }
[[ -f "$binary" ]] || { echo "No executable at $binary" >&2; exit 1; }
context="$(mktemp -d)"
trap 'rm -rf "$context"' EXIT
cp "$HERE/Dockerfile" "$HERE/.dockerignore" "$context/"
mkdir -p "$context/bin"
# Release assets are downloaded without the executable bit.
install -m 0755 "$binary" "$context/bin/pockymoe"
# Ask the executable in the image it is built for, not on the build host.
version="$(docker run --rm --platform linux/amd64 --network none --entrypoint /b/pockymoe \
  -v "$context/bin/pockymoe:/b/pockymoe:ro" "$environment" version)"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Unexpected runtime version: $version" >&2; exit 1; }
if [[ -d "$web" ]]; then
  cp -R "$web" "$context/web"
else
  python3 -I -m zipfile -e "$web" "$context/web"
fi
[[ -f "$context/web/index.html" ]] || { echo "The Web bundle has no index.html" >&2; exit 1; }

docker build --platform linux/amd64 \
  --build-arg "ENVIRONMENT_IMAGE=$environment" \
  --build-arg "POCKYMOE_VERSION=$version" \
  --tag "$tag" "$context"
