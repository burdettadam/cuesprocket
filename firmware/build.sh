#!/bin/sh
# Compile all supported profiles. Arduino CLI reports flash and static SRAM.
set -eu
cd "$(dirname "$0")"
for profile in strip compact power; do
    case "$profile" in
        strip) flags='' ;;
        compact) flags=-DCUE_PIXELS=96 ;;
        power) flags=-DCUE_POWER ;;
    esac
    echo "Nano $profile"
    arduino-cli compile --fqbn arduino:avr:nano --build-property "compiler.cpp.extra_flags=$flags" CueReceiver
done
