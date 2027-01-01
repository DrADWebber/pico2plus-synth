#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Talk to the firmware's USB serial port (the board's USB-C socket): the main firmware prints stats once a second,
# the bench (`dev/flash.sh --bin bench`) prints rounds.
#
#   dev/serial.sh port            print the port (COM5, /dev/ttyACM0, ...) or fail if the board isn't there
#   dev/serial.sh read [SECONDS]  print what the board sends for SECONDS (default 10)
#   dev/serial.sh round [SECONDS] wait for the next complete bench round and print just that (default timeout 120)
#   dev/serial.sh send TEXT       send TEXT as a console line (e.g. `b` = restart into the USB bootloader,
#                                 `gen g1 st=techno s=2a` = play a generated track, `stop`, `hash`)
#   dev/serial.sh ask TEXT [SECONDS]  send TEXT and print the reply for SECONDS (default 3), stats lines left out
#
# On WSL the board stays a Windows device: the port is found and read through powershell.exe (no usbipd needed).
# On Linux (or WSL with the board attached by usbipd) it uses /dev/ttyACM*; on macOS /dev/cu.usbmodem* (and GNU
# coreutils' `timeout`).
# The board is found by its USB id 1209:0001 (pid.codes test id, set in firmware/src/main.rs).
set -euo pipefail

cmd="${1:-read}"
arg="${2:-}"

on_wsl() { grep -qi microsoft /proc/version 2>/dev/null && command -v powershell.exe >/dev/null; }

linux_port() {
    local d
    # *fruitjam-synth*: the project's former name, still in the USB product string of a board running older
    # firmware (found too, so dev/flash.sh can restart it into the bootloader).
    for d in /dev/serial/by-id/*pico2plus-synth* /dev/serial/by-id/*fruitjam-synth* /dev/ttyACM* /dev/cu.usbmodem*; do
        [ -e "$d" ] && { echo "$d"; return 0; }
    done
    return 1
}

# PowerShell: the COM name of the device with our USB id.
PS_FIND='$d = Get-CimInstance Win32_PnPEntity | Where-Object { $_.DeviceID -like "USB\VID_1209&PID_0001*" -and $_.Name -match "\((COM\d+)\)" } | Select-Object -First 1
if ($d -and $d.Name -match "\((COM\d+)\)") { $Matches[1] } else { exit 1 }'

win_port() { powershell.exe -NoProfile -Command "$PS_FIND" 2>/dev/null | tr -d '\r'; }

port() {
    if on_wsl && ! linux_port >/dev/null 2>&1; then
        win_port
    else
        linux_port
    fi
}

# Reads for $1 seconds; with $2 = round, stops after the last row of a complete round.
win_read() {
    local secs="$1" mode="${2:-}" com
    com="$(win_port)" || { echo "board not found (USB id 1209:0001): is our firmware running?" >&2; return 1; }
    powershell.exe -NoProfile -Command "
\$p = New-Object System.IO.Ports.SerialPort '$com', 115200
\$p.DtrEnable = \$true; \$p.ReadTimeout = 200; \$p.NewLine = \"\`n\"
\$p.Open()
\$end = (Get-Date).AddSeconds($secs); \$inRound = \$false
try {
  while ((Get-Date) -lt \$end) {
    try { \$line = \$p.ReadLine() } catch [System.TimeoutException] { continue }
    \$line = \$line.TrimEnd(\"\`r\")
    if ('$mode' -eq 'round') {
      if ((\$line -like '== pico2plus-synth bench*') -or (\$line -like '== fruitjam-synth bench*')) { \$inRound = \$true }
      if (-not \$inRound) { continue }
      [Console]::Out.WriteLine(\$line)
      if (\$line -match '^sequencer ') { break }
    } else { [Console]::Out.WriteLine(\$line) }
  }
} finally { \$p.Close() }" | tr -d '\r'
}

win_send() {
    local com
    com="$(win_port)" || { echo "board not found (USB id 1209:0001): is our firmware running?" >&2; return 1; }
    powershell.exe -NoProfile -Command "
\$p = New-Object System.IO.Ports.SerialPort '$com', 115200
\$p.DtrEnable = \$true; \$p.Open(); \$p.Write('$1' + [char]13); Start-Sleep -Milliseconds 200; \$p.Close()" >/dev/null
}

# Sends $1 and prints what comes back for $2 seconds on the same open port (a reply sent before a separate reader
# opens is lost), without the once-a-second stats lines.
win_ask() {
    local text="$1" secs="$2" com
    com="$(win_port)" || { echo "board not found (USB id 1209:0001): is our firmware running?" >&2; return 1; }
    # The text goes through the environment, so quotes in it (8.3 names can hold an apostrophe) need no escaping.
    ASK_TEXT="$text" WSLENV="${WSLENV:+$WSLENV:}ASK_TEXT" powershell.exe -NoProfile -Command "
\$p = New-Object System.IO.Ports.SerialPort '$com', 115200
\$p.DtrEnable = \$true; \$p.ReadTimeout = 200; \$p.NewLine = \"\`n\"
\$p.Open()
try {
  # Drain what queued while no one was reading first: the board drops text that doesn't fit its 1 KB buffer, so a
  # reply sent into a full one would be lost.
  \$drain = (Get-Date).AddMilliseconds(500)
  while ((Get-Date) -lt \$drain) { try { [void]\$p.ReadExisting(); Start-Sleep -Milliseconds 50 } catch {} }
  \$p.Write(\$env:ASK_TEXT + [char]13)
  \$end = (Get-Date).AddSeconds($secs)
  while ((Get-Date) -lt \$end) {
    try { \$line = \$p.ReadLine() } catch [System.TimeoutException] { continue }
    \$line = \$line.TrimEnd(\"\`r\")
    if (\$line -notlike 'stats:*') { [Console]::Out.WriteLine(\$line) }
  }
} finally { \$p.Close() }" | tr -d '\r'
}

# Raw 115200 baud on the port: GNU stty takes the device with -F, macOS's with -f.
set_raw() { if [ "$(uname)" = Darwin ]; then stty -f "$1" raw -echo 115200; else stty -F "$1" raw -echo 115200; fi; }

linux_read() {
    local secs="$1" mode="${2:-}" dev
    dev="$(linux_port)" || { echo "board not found (/dev/ttyACM*): is our firmware running?" >&2; return 1; }
    set_raw "$dev"
    if [ "$mode" = round ]; then
        timeout "$secs" awk '/^== (pico2plus|fruitjam)-synth bench/{r=1} r{sub(/\r$/,""); print; fflush()} r && /^sequencer /{exit}' "$dev" || true
    else
        timeout "$secs" cat "$dev" | tr -d '\r' || true
    fi
}

use_windows() { on_wsl && ! linux_port >/dev/null 2>&1; }

case "$cmd" in
    port) port ;;
    read)
        if use_windows; then win_read "${arg:-10}"; else linux_read "${arg:-10}"; fi ;;
    round)
        if use_windows; then win_read "${arg:-120}" round; else linux_read "${arg:-120}" round; fi ;;
    send)
        [ -n "$arg" ] || { echo "usage: dev/serial.sh send TEXT" >&2; exit 2; }
        if use_windows; then
            win_send "$arg"
        else
            dev="$(linux_port)" || { echo "board not found" >&2; exit 1; }
            set_raw "$dev"
            printf '%s\r' "$arg" > "$dev"
        fi ;;
    ask)
        [ -n "$arg" ] || { echo "usage: dev/serial.sh ask TEXT [SECONDS]" >&2; exit 2; }
        secs="${3:-3}"
        if use_windows; then
            win_ask "$arg" "$secs"
        else
            dev="$(linux_port)" || { echo "board not found" >&2; exit 1; }
            set_raw "$dev"
            timeout 0.5 cat "$dev" >/dev/null || true # drain (see win_ask)
            { timeout "$secs" cat "$dev" | tr -d '\r' | grep -v '^stats:' || true; } &
            sleep 0.2; printf '%s\r' "$arg" > "$dev"; wait
        fi ;;
    *) echo "usage: dev/serial.sh port | read [SECONDS] | round [SECONDS] | send TEXT | ask TEXT [SECONDS]" >&2; exit 2 ;;
esac
