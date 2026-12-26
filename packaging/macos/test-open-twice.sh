#!/bin/sh
# The app must show its start window each time it is opened, also while a PC
# is running. Usage: test-open-twice.sh PC-5x86.app
APP=$(cd "$1" && pwd)
MAIN="$APP/Contents/MacOS/pc5x86"
HELPER="$APP/Contents/Helpers/PC-5x86 Machine.app/Contents/MacOS/pc5x86"
PC="$HOME/Open Twice Test"
mkdir -p "$PC"
printf 'name = "Open Twice Test"\n' > "$PC/pc5x86.toml"
running() { pgrep -f "^$1" | wc -l | tr -d ' '; }
fail() { echo "FAILED: $1"; ps -axo pid,args | grep pc5x86; status=1; }
status=0

"$MAIN" --pc "Open Twice Test"   # hands the PC over to the inner app
sleep 8
[ "$(running "$HELPER")" = 1 ] || fail "the PC runs in the inner app"
[ "$(running "$MAIN")" = 0 ] || fail "the outer app has ended"
open "$APP"
sleep 8
[ "$(running "$MAIN")" = 1 ] || fail "opening the app again shows the start window"
[ "$(running "$HELPER")" = 1 ] || fail "the PC is still running"
screencapture -x "${RUNNER_TEMP:-/tmp}/open-twice.png" || true
pkill -f "$APP"
[ $status = 0 ] && echo "ok"
exit $status
