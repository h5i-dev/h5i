#!/usr/bin/env bash
# How long a DeviceEngine masks interrupts: runs examples/embedded/cs-bench
# on an STM32F407 in Renode (a DWT cycle counter at 168 MHz, one
# instruction per cycle) and prints the critical sections per workload.
#
#   scripts/embedded/install-renode.sh      # once
#   scripts/embedded/cs-bench.sh
#
# Environment: RENODE (default ~/.local/opt/renode/renode), FIRMWARE (a
# prebuilt ELF; skips the build), CARGO_TARGET_DIR.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
renode="${RENODE:-$HOME/.local/opt/renode/renode}"
dir="$root/examples/embedded/cs-bench"

if [ -z "${FIRMWARE:-}" ]; then
    (cd "$dir" && cargo build --release --locked)
    FIRMWARE="${CARGO_TARGET_DIR:-$dir/target}/thumbv7em-none-eabihf/release/cs-bench"
fi
[ -x "$renode" ] || { echo "no Renode at $renode: run scripts/embedded/install-renode.sh" >&2; exit 2; }

addr=$(llvm-nm "$FIRMWARE" | awk '/ RESULTS$/ {print $1}')
[ -n "$addr" ] || { echo "no RESULTS in $FIRMWARE" >&2; exit 2; }
cmds="mach create \"bench\"; machine LoadPlatformDescription @platforms/boards/stm32f4_discovery.repl;"
cmds="$cmds machine LoadPlatformDescriptionFromString \"dwt: Miscellaneous.DWT @ sysbus 0xE0001000 { frequency: 168000000 }\";"
cmds="$cmds sysbus.cpu PerformanceInMips 168; sysbus LoadELF @$FIRMWARE; emulation RunFor \"00:00:01\";"
for i in $(seq 0 21); do
    cmds="$cmds sysbus ReadDoubleWord 0x$(printf %x $((0x$addr + 4 * i)));"
done
"$renode" --disable-xwt --console --plain -e "$cmds quit" 2>&1 | tr -d '\r' | python3 -c '
import sys
w = [int(l, 16) for l in sys.stdin if l.startswith("0x")]
if len(w) != 22 or w[0] != 0xC5B30001:
    sys.exit("the benchmark did not finish: %r" % w)
print("%-20s %8s %8s %8s" % ("workload", "sections", "max", "mean"))
for i, name in enumerate(["thermostat write", "thermostat read", "1 KiB write", "1 KiB read"]):
    mx, total, n = w[1 + 3 * i: 4 + 3 * i]
    print("%-20s %8d %8d %8.1f" % (name, n, mx, total / n))
for i, name in enumerate(["1 KiB read-only cmd", "1 KiB read, summed"]):
    mx, total, n = w[15 + 3 * i: 18 + 3 * i]
    print("%-20s %8d %8d %8.1f" % (name, n, mx, total / n))
print("1 KiB transition + apply, outside any section: %d cycles" % w[13])
print("stack of one write: 1 KiB snapshot %d bytes, thermostat %d bytes" % (w[20], w[21]))
'
