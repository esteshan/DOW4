#!/usr/bin/env bash
# One-shot health/state check (read-only). Run at session start and after every inject.
#   bash tools/check.sh          state + health
# Prints: game process + responding, reader status, battle/faction/tick, active settings profile,
# recent overlay toggles by the user, PANIC/panicked/threw lines, heartbeat, the TrueString
# known-answer, GAMEMASTER match context and recordings. Never sends anything to the game.
cd "$(dirname "$0")/.." || exit 1
INJ=./target/release/dow4-inject.exe
r() { "$INJ" "$@" 2>&1 | tr -d '\r'; }

echo "== process"
powershell -NoProfile -Command "\$p = Get-Process DawnOfWar4 -ErrorAction SilentlyContinue; if (\$p) { 'pid ' + \$p.Id + '  responding ' + \$p.Responding } else { 'DawnOfWar4 not running' }" | tr -d '\r'
echo "== reader"
r status | tail -2
echo "== battle"
r player | grep -E "^(battle|faction|subfaction|  Requisition|  Power|  Population|error)"
echo "== settings.ini (active profile; it resumes on every inject)"
tr '\n' ' ' < runtime/settings.ini; echo
ls runtime/profiles 2>/dev/null | sed 's/^/  saved profile: /'
echo "== user toggles in the overlay (last 5)"
grep "(overlay)" runtime/dow4_reader.log 2>/dev/null | tail -5
echo "== health"
r log 400 | grep -E "PANIC|panicked[^=]|threw" | tail -3
r log 400 | grep "heartbeat" | tail -1
r statics System.Boolean | grep TrueString
echo "== GAMEMASTER"
r gm model | head -2
r gm history | head -4
