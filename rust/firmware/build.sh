#!/usr/bin/env bash
# Builds a holey application hex (51.292 by default, 51.27, or the planner 51.30, 51.31 or 51.32) from its pinned commit and checks
# it against holey-<version>.sha256. Usage: build.sh <out.hex> [version]. Needs git, python3 and network; PlatformIO in a venv.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="${1:?usage: build.sh <out.hex> [51.292|51.27|51.30|51.31|51.32]}"
version="${2:-51.292}"
case "$version" in
  51.292) repo=https://github.com/Orob-Maslow/Firmware.git commit=0064955de1bc0ea6a186e1e124bbdd5534890d17 ;;
  # The commit WebControl v0.94's buildFirmware.sh bundled as holey.
  51.27) repo=https://github.com/madgrizzle/Firmware.git commit=950fb23396171cbd456c2d4149455cc45f5e6bc3 ;;
  # Tag v51.30: the planner firmware.
  51.30) repo=https://github.com/designfrontier/Firmware.git commit=3fbb316b3498a82b71d784860cd3d599472bacd5 ;;
  # Tag v51.31: the planner firmware with feed hold.
  51.31) repo=https://github.com/designfrontier/Firmware.git commit=d39547098d230fc30056e3b3b5822eb0f4b44e1a ;;
  # Tag v51.32: the motors let go during a feed hold.
  51.32) repo=https://github.com/designfrontier/Firmware.git commit=ef58764312ba52d9cc22e15fe704f24aba2d286d ;;
  *) echo "no pinned holey $version; use 51.292, 51.27, 51.30, 51.31 or 51.32" >&2; exit 2 ;;
esac
platformio_version=6.1.16
atmelavr_version=4.2.0
servo_version=1.2.2
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git init --quiet "$work/src"
git -C "$work/src" fetch --quiet --depth 1 "$repo" "$commit"
git -C "$work/src" checkout --quiet FETCH_HEAD
[ "$(git -C "$work/src" rev-parse HEAD)" = "$commit" ]
grep -q "^#define VERSIONNUMBER $version\$" "$work/src/cnc_ctrl_v1/Maslow.h"

"${PYTHON:-python3}" -m venv "$work/pio"
"$work/pio/bin/pip" install --quiet "platformio==$platformio_version"
# 51.292 and 51.27 pin atmelavr@1.12.2, which the PlatformIO registry no longer serves; this pin fixes the compiler instead.
sed -i.orig 's/^platform = atmelavr@1\.12\.2$/platform = atmelavr@'"$atmelavr_version"'/' "$work/src/platformio.ini"
grep -q "^platform = atmelavr@$atmelavr_version\$" "$work/src/platformio.ini"
export PLATFORMIO_CORE_DIR="$work/core"
# Newer Arduino cores no longer bundle Servo, which Maslow.h includes.
(cd "$work/src" && "$work/pio/bin/pio" pkg install -e megaatmega2560 -l "arduino-libraries/Servo@$servo_version" >&2)
(cd "$work/src" && "$work/pio/bin/pio" run -e megaatmega2560 >&2)

hex="$work/src/.pio/build/megaatmega2560/firmware.hex"
actual="$( (sha256sum "$hex" 2>/dev/null || shasum -a 256 "$hex") | cut -d' ' -f1)"
pin="holey-$version.sha256"
pinned="$(tr -d '[:space:]' 2>/dev/null <"$here/$pin" || true)"
if [ "$actual" != "$pinned" ]; then
  echo "firmware.hex is $actual, but $pin pins ${pinned:-nothing}" >&2
  [ -n "${KEEP_UNPINNED:-}" ] && cp "$hex" "$out"
  exit 1
fi
cp "$hex" "$out"
echo "$out: $actual"
