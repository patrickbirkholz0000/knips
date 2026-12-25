#!/bin/zsh
# Selbsttests ohne Fenster auf dem Bildschirm, mehrere gleichzeitig: scripts/selftest.sh [<test> …]
# Jeder Test bekommt eine eigene Einstellungs-Domäne und einen eigenen Ordner; am Ende steht je Test eine Zeile.
#   KNIPS_BIN   anderes Programm (Standard: build/Knips.app/Contents/MacOS/Knips)
#   KNIPS_OUT   Ausgabeordner (Standard: neuer Ordner in $TMPDIR)
#   KNIPS_ARCH  Teil des Universal-Programms: x86_64 oder arm64
#   JOBS        wie viele gleichzeitig (Standard: 4)
set -u
cd "$(dirname "$0")/.."

TESTS=("$@")
(( ${#TESTS} )) || TESTS=(render detect output import safety robust placement stitch video track audiomix telemetry update)
BIN="${KNIPS_BIN:-$PWD/build/Knips.app/Contents/MacOS/Knips}"
OUT="${KNIPS_OUT:-$(mktemp -d -t knips-selbsttest)}"
RUN=("$BIN")
[[ -n "${KNIPS_ARCH:-}" ]] && RUN=(arch "-$KNIPS_ARCH" "$BIN")
[[ -x "$BIN" ]] || { echo "Programm fehlt: $BIN (erst scripts/build.sh)"; exit 2; }
# Diese Tests lesen Text. macOS bereitet die Texterkennung für jede neue Programmdatei einmal vor (macOS 27: knapp 30 s). Fragen
# mehrere Prozesse gleichzeitig danach, bekommen sie Fehler statt Text. Deshalb erst einer allein, solange laufen die anderen.
READING=(detect output safety video track ocr-bench)
mkdir -p "$OUT"
rm -f "$OUT"/*.fehler(N)
# Die Tests leeren ihre Einstellungen am Ende, macOS lässt leere Dateien liegen (die letzten schreibt es erst nach dem Ende).
tidy() { find ~/Library/Preferences -maxdepth 1 -name 'de.birkgroup.knips.sandbox.*-*.plist' -size -43c -delete }
tidy

one() {
  local test="$1" start=$SECONDS code
  KNIPS_TEST_DOMAIN="$test-$$" "${RUN[@]}" --selftest "$test" "$OUT/$test" > "$OUT/$test.log" 2>&1
  code=$?
  if (( code == 0 )); then
    echo "ok      $test ($((SECONDS - start)) s)"
  else
    touch "$OUT/$test.fehler"
    echo "FEHLER  $test ($((SECONDS - start)) s, Code $code): $(tail -1 "$OUT/$test.log" | cut -c1-400)"
  fi
}

launch() {
  while (( $(jobs -r | wc -l) >= ${JOBS:-4} )); do sleep 0.2; done
  one "$1" &
}

reading=(${TESTS:*READING})
if (( ${#reading} )); then
  KNIPS_TEST_DOMAIN="prepare-$$" "${RUN[@]}" --selftest prepare "$OUT/prepare" > "$OUT/prepare.log" 2>&1 &
  prepare=$!
fi
for test in ${TESTS:|READING}; do launch "$test"; done
if (( ${#reading} )); then
  wait $prepare || echo "Hinweis: Texterkennung nicht vorbereitet ($(tail -1 "$OUT/prepare.log"))"
  for test in $reading; do launch "$test"; done
fi
wait
tidy
echo "Protokolle: $OUT"
failed=("$OUT"/*.fehler(N))
exit $(( ${#failed} > 0 ))
