#!/usr/bin/env bash
# Read-only watch of the running game for ~2 minutes (8 samples, 15 s apart). Usage: bash tools/watch.sh [OUTFILE] (run in the background).
# Uses only read commands; never the automation `status` commands (they run a feature pass).
cd /c/Users/estes/gamehck/DOW4 || exit 1
INJ=./target/release/dow4-inject.exe
OUT=${1:-runtime/watch_out.txt}
: > "$OUT"
echo "start $(date +%H:%M:%S)  log lines $(wc -l < runtime/dow4_reader.log)" >> "$OUT"
PL="$LOCALAPPDATA/../LocalLow/KingArt GmbH/DawnOfWar4/Player.log"
echo "player.log lines $(wc -l < "$PL")" >> "$OUT"
for i in 1 2 3 4 5 6 7 8; do
  {
    echo "=== sample $i $(date +%H:%M:%S)"
    echo "responding $(powershell -NoProfile -c '(Get-Process DawnOfWar4).Responding' 2>&1 | tr -d '\r')"
    $INJ player | grep -E "^battle|Requisition|Power|Waaagh|Population|slot check"
    $INJ units | head -1
    $INJ buildings | head -1
    $INJ enemy | head -1
    $INJ wargear | head -1
    $INJ research | head -1
    $INJ autocast scan | head -1
    $INJ overlay
    $INJ statics System.Boolean | grep TrueString
  } >> "$OUT" 2>&1
  [ $i -lt 8 ] && sleep 15
done
echo "end $(date +%H:%M:%S)" >> "$OUT"
