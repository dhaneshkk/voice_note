#!/bin/sh
# Checks the real speech engine on real speech. Needs the nano and tiny models in
# ./models.
# Usage: tests/speech.sh [program]
set -eu
cd "$(dirname "$0")/.."
program=${1:-target/release/voice-note}
work=$(mktemp -d)
server=
trap '[ -z "$server" ] || kill $server 2>/dev/null; rm -rf "$work"' EXIT
fail() { echo "FAIL: $1"; cat "$work"/*.txt "$work/log"; exit 1; }

"$program" benchmark tests/jfk.wav --idle-minutes 0 >"$work/clear.txt" 2>"$work/log"
grep -q "ask not what your country can do for you, ask what you can do for your country" "$work/clear.txt" ||
    fail "clear speech is wrong"
echo "ok: clear speech"

"$program" benchmark tests/jfk.wav --model tiny --idle-minutes 0 >"$work/tiny.txt" 2>"$work/log"
grep -qi "what your country can do for you" "$work/tiny.txt" || fail "the small model is wrong"
echo "ok: the small model"

# 11 s of speech, then 40 s of a loud hum: the model would invent text for it
python3 - "$work/hum.wav" <<'P'
import array, math, sys, wave
speech = wave.open("tests/jfk.wav").readframes(10**9)
hum = array.array("h", (int(3000 * math.sin(i * .04)) for i in range(40 * 16000))).tobytes()
with wave.open(sys.argv[1], "wb") as w:
    w.setparams((1, 2, 16000, 0, "NONE", ""))
    w.writeframes(speech + hum)
P
"$program" benchmark "$work/hum.wav" --idle-minutes 0 >"$work/hum.txt" 2>"$work/log"
[ "$(sed -n 1p "$work/hum.txt")" = "$(sed -n 1p "$work/clear.txt")" ] || fail "text was invented"
grep -q "No speech was found from 0:1" "$work/hum.txt" || fail "the silent part was not reported"
echo "ok: nothing invented without speech"

# Kill the engine in the middle of its work
"$program" serve --listen 127.0.0.1:0 --data "$work/data" >"$work/server.txt" 2>"$work/log" &
server=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do grep -q Open "$work/server.txt" && break; sleep 1; done
url=$(awk '/Open/ { print $2 }' "$work/server.txt")
post() { curl -sS -m 120 -H "X-Statement: 1" "$@"; }
send() {
    id=$(post -d '{"writer":"w"}' "$url/api/drafts" | sed 's/.*"id":"\([^"]*\)".*/\1/')
    post --data-binary @tests/jfk.wav "$url/api/drafts/$id/recordings/0" >/dev/null
    post -X POST "$url/api/drafts/$id/recordings/0/text"
}

# The preview, one second at a time, while nothing else is in memory
python3 - "$url" >"$work/preview.txt" <<'P'
import json, sys, urllib.request, wave
sound = wave.open("tests/jfk.wav").readframes(10**9)
for at in range(0, len(sound), 32000):
    last = str(at + 32000 >= len(sound)).lower()
    request = urllib.request.Request(
        f"{sys.argv[1]}/api/live/test?at={at // 2}&last={last}",
        sound[at : at + 32000], {"X-Statement": "1"})
    print(json.load(urllib.request.urlopen(request))["text"])
P
sed '$d' "$work/preview.txt" | grep -qi "ask not" || fail "no words before the end"
tail -1 "$work/preview.txt" | grep -qi "what you can do for your country" || fail "the preview is wrong"
code=$(post -o "$work/refused.txt" -w "%{http_code}" -X POST "$url/api/drafts/x/recordings/0/text?choice=tiny")
[ "$code" = 400 ] || fail "the small model wrote a statement"
echo "ok: preview"

send >"$work/first.txt"
send >"$work/killed.txt" &
request=$!
sleep 0.5
pkill -9 -P $server || fail "no engine process to kill"
wait $request
grep -q "ask not" "$work/killed.txt" || fail "a killed engine lost the statement"
curl -sS "$url/healthz" | grep -q '"speech_engine_failures":1' || fail "the crash was not counted"
echo "ok: survives a killed engine"
