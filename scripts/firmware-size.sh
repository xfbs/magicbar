#!/usr/bin/env sh
# How much flash and RAM the firmware uses, as a Markdown table.
#
#   scripts/firmware-size.sh [ELF]
#
# Needs the llvm-tools component (`rustup component add llvm-tools`). Limits are
# from firmware/memory.x.
set -eu

elf=${1:-firmware/target/thumbv8m.main-none-eabihf/release/magicbar-firmware}
sysroot=$(rustc --print sysroot)
size=$(find "$sysroot/lib/rustlib" -name llvm-size -type f | head -n 1)
if [ -z "$size" ]; then
    echo "llvm-size not found: rustup component add llvm-tools" >&2
    exit 1
fi

flash_limit=$(( (2048 - 64) * 1024 ))
ram_limit=$(( 512 * 1024 ))

"$size" -A "$elf" | awk -v flash_limit="$flash_limit" -v ram_limit="$ram_limit" '
    # Flash: everything placed at 0x1000_0000 and up, plus the initial values of .data.
    $3 >= 268435456 && $3 < 536870912 { flash += $2 }
    $1 == ".data" { flash += $2; ram += $2; data = $2 }
    $1 == ".bss" { ram += $2; bss = $2 }
    $1 == ".uninit" { ram += $2; uninit = $2 }
    END {
        printf "| | used | of | |\n|---|---:|---:|---:|\n"
        printf "| flash | %d KiB | %d KiB | %.0f %% |\n", flash / 1024, flash_limit / 1024, 100 * flash / flash_limit
        printf "| RAM (static) | %d KiB | %d KiB | %.0f %% |\n", ram / 1024, ram_limit / 1024, 100 * ram / ram_limit
        printf "\nRAM: .data %d, .bss %d, .uninit %d bytes. The rest is stack.\n", data, bss, uninit
    }'
