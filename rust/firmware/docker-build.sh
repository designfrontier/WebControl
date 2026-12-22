#!/usr/bin/env bash
# Runs build.sh in the arm64 Ubuntu image the pinned digests were made in; the compiler's output differs between hosts,
# so CI builds on an arm64 runner too. Usage: docker-build.sh <out-dir> [version]; writes <out-dir>/holey-<version>.hex.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
version="${2:-51.292}"
case "$version" in
  51.292 | 51.27 | 51.30 | 51.31 | 51.32) ;;
  *) echo "no pinned holey $version; use 51.292, 51.27, 51.30, 51.31 or 51.32" >&2; exit 2 ;;
esac
out="$(mkdir -p "${1:?usage: docker-build.sh <out-dir> [51.292|51.27|51.30|51.31|51.32]}" && cd "$1" && pwd)"
image=ubuntu:24.04@sha256:2198e4c65076e9cb0b3d695219df667c0e3b0072da64ca3c2648aca17dcecaf5

docker run --rm --platform linux/arm64 -e KEEP_UNPINNED -v "$here:/fw:ro" -v "$out:/out" "$image" bash -c '
  set -euo pipefail
  apt-get update -qq >/dev/null
  apt-get install -y -qq git python3 python3-venv ca-certificates >/dev/null
  bash /fw/build.sh "/out/holey-$1.hex" "$1"' bash "$version"
