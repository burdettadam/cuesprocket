#!/bin/sh
# Compile all supported profiles. Arduino CLI reports flash and static SRAM.
set -eu
export LC_ALL=C
cd "$(dirname "$0")"
for profile in strip compact power; do
    case "$profile" in
        strip) flags='' ;;
        compact) flags=-DCUE_PIXELS=96 ;;
        power) flags=-DCUE_POWER ;;
    esac
    echo "Nano $profile"
    stats=$(arduino-cli compile --fqbn arduino:avr:nano --build-property "compiler.cpp.extra_flags=$flags" CueReceiver)
    printf '%s\n' "$stats"
    flash=$(printf '%s\n' "$stats" | awk '/^Sketch uses / {print $3}')
    ram=$(printf '%s\n' "$stats" | awk '/^Global variables use / {print $4}')
    case "$profile" in
        power) limit=3500; memory=224 ;;
        *) limit=5200; memory=256 ;;
    esac
    if ! [ "$flash" -le "$limit" ] || ! [ "$ram" -le "$memory" ]; then
        echo "Size check failed for $profile (flash $limit, static SRAM $memory)" >&2
        exit 1
    fi
done
