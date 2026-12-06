#!/usr/bin/env bash
# Build, test, show what will resume, eject, inject, verify, clean: the whole inject protocol in
# one command (CLAUDE.md "Before injecting" + "After every inject").
#   bash tools/reinject.sh          the full protocol (refuses if the build warns or a test fails)
#   bash tools/reinject.sh --dry    build + warnings + tests + what would resume; no eject/inject
# Tell the user what resumes BEFORE running it (the settings line it prints is the active profile).
cd "$(dirname "$0")/.." || exit 1
INJ=./target/release/dow4-inject.exe
DRY=0
[ "${1:-}" = "--dry" ] && DRY=1

echo "== build"
if ! out=$(cargo build --release 2>&1); then
    tail -30 <<<"$out"
    echo "BUILD FAILED"
    exit 1
fi
if grep -qE "^warning" <<<"$out"; then
    grep -E "^warning" -A 8 <<<"$out" | head -30
    echo "BUILD HAS WARNINGS: fix them first"
    exit 1
fi
echo "ok"

echo "== tests"
if ! t=$(cargo test --release 2>&1); then
    grep -E "FAILED|panicked|^error" -A 4 <<<"$t" | head -30
    echo "TESTS FAILED"
    exit 1
fi
grep -E "test result" <<<"$t" | grep -v " 0 passed"

echo "== resumes (settings.ini)"
tr '\n' ' ' < runtime/settings.ini
echo
if [ "$DRY" = 1 ]; then
    echo "dry run: no eject/inject"
    exit 0
fi

echo "== eject / inject"
"$INJ" eject 2>&1 | tr -d '\r' | tail -1
"$INJ" inject 2>&1 | tr -d '\r' | tail -1
# Give the worker time for its first passes (index, settings, battle context).
sleep 8
bash tools/check.sh | sed -n '/== process/,/== reader/p;/== health/,$p'
"$INJ" clean 2>&1 | tr -d '\r' | tail -1
