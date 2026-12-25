#!/bin/bash
# Baut build/Knips.app (Release) und signiert es mit Resources/Knips.entitlements — mit Hardened Runtime, außer ad hoc.
#
# Signatur-Identität (es wird immer per SHA-1 signiert, Namen sind nicht eindeutig):
#   1. KNIPS_SIGN_IDENTITY (SHA-1 oder exakter Name aus `security find-identity -v -p codesigning`,
#      „-“ = ad hoc) — gilt für eigene und für Weitergabe-Builds
#   2. RELEASE=1 (Weitergabe, package.sh): die erste gültige „Developer ID Application“-Identität
#   3. sonst wie bisher die letzte „Apple Development“-Identität der Liste. Eigene Builds (install.sh)
#      bleiben damit bei derselben Identität, die Bildschirmaufnahme-Freigabe der installierten App bleibt.
#   4. sonst ad hoc (Freigabe muss nach jedem Build neu erteilt werden). Ohne Hardened Runtime: Die lässt nur
#      Bibliotheken mit derselben Team-ID zu, ad hoc hat keine — die App startete dann wegen Sparkle.framework nicht.
# Developer ID wird mit sicherem Zeitstempel signiert (braucht Netz), Apple Development ohne (schnell,
# offline). KNIPS_TIMESTAMP=1 bzw. =0 erzwingt bzw. unterdrückt ihn.
#
# Variablen: RELEASE=1 (ohne Entwickler-Code, ohne Symbole), UNIVERSAL=1 (arm64 + x86_64).
set -euo pipefail
cd "$(dirname "$0")/.."

APP=build/Knips.app
BUNDLE_ID=de.birkgroup.knips
ENTITLEMENTS=Resources/Knips.entitlements
VERSION=$(git describe --tags --abbrev=0 2>/dev/null | sed 's/^v//' || true)
VERSION=${VERSION:-$(plutil -extract CFBundleShortVersionString raw Resources/Info.plist 2>/dev/null || echo 1.0.0)}
BUILD_NUMBER=$(git rev-list --count HEAD 2>/dev/null || echo 1)

[[ -f Resources/AppIcon.icns ]] || swift scripts/make-icon.swift

# --- Signatur-Identität bestimmen --------------------------------------------------------------------
IDENTITIES=$(security find-identity -v -p codesigning 2>/dev/null || true)
# Name zu einer SHA-1 aus der Liste (leer, wenn nicht vorhanden).
identity_name() { awk -v h="$1" '$2 == h { sub(/^[^"]*"/, ""); sub(/"[^"]*$/, ""); print; exit }' <<<"$IDENTITIES"; }

IDENTITY=${KNIPS_SIGN_IDENTITY:-}
if [[ -n "$IDENTITY" && "$IDENTITY" != "-" ]]; then
  if [[ ! "$IDENTITY" =~ ^[0-9A-Fa-f]{40}$ ]]; then
    MATCHES=$(awk -v n="$IDENTITY" 'index($0, "\"" n "\"") { print $2 }' <<<"$IDENTITIES" | sort -u)
    if [[ -z "$MATCHES" ]]; then
      echo "✗ KNIPS_SIGN_IDENTITY '${IDENTITY}' ist keine gültige Signatur-Identität." >&2; exit 1
    elif [[ $(wc -l <<<"$MATCHES") -gt 1 ]]; then
      echo "✗ KNIPS_SIGN_IDENTITY '${IDENTITY}' ist mehrdeutig — bitte die SHA-1 angeben:" >&2
      grep -F "\"$IDENTITY\"" <<<"$IDENTITIES" >&2; exit 1
    fi
    IDENTITY=$MATCHES
  fi
  IDENTITY=$(tr '[:lower:]' '[:upper:]' <<<"$IDENTITY")
  [[ -n "$(identity_name "$IDENTITY")" ]] || { echo "✗ Keine gültige Signatur-Identität mit SHA-1 $IDENTITY." >&2; exit 1; }
elif [[ -z "$IDENTITY" ]]; then
  if [[ "${RELEASE:-0}" == "1" ]]; then
    IDENTITY=$(awk '/"Developer ID Application: / { print $2; exit }' <<<"$IDENTITIES")
  fi
  # Unverändert die bisherige Auswahl (letzte „Apple Development“-Zeile), damit die Freigabe bleibt.
  [[ -n "$IDENTITY" ]] || IDENTITY=$(awk '/Apple Development/ {print $2}' <<<"$IDENTITIES" | tail -1)
fi

if [[ -z "$IDENTITY" || "$IDENTITY" == "-" ]]; then
  echo "⚠︎ Keine Signatur-Identität gefunden — ad hoc signiert (Freigabe muss nach jedem Update neu erteilt werden)."
  IDENTITY="-"
  NAME="ad hoc"
  TS=--timestamp=none
else
  NAME=$(identity_name "$IDENTITY")
  TIMESTAMP=0
  [[ "$NAME" == "Developer ID Application: "* ]] && TIMESTAMP=1
  TIMESTAMP=${KNIPS_TIMESTAMP:-$TIMESTAMP}
  if [[ "$TIMESTAMP" == "1" ]]; then TS=--timestamp; else TS=--timestamp=none; fi
fi
SIGN=(--force --entitlements "$ENTITLEMENTS" --identifier "$BUNDLE_ID" "$TS")
# Verschachtelter Code (Sparkle) behält seine eigenen Kennungen und bekommt keine Entitlements von Knips.
SIGN_NESTED=(--force "$TS")
if [[ "$IDENTITY" != "-" ]]; then
  SIGN+=(--options runtime)
  SIGN_NESTED+=(--options runtime)
fi

# Eigene Builds enthalten Selbsttests und Test-Befehle (KNIPS_DEV); RELEASE=1 lässt sie weg (Weitergabe).
SWIFT_ARGS=(-c release)
if [[ "${RELEASE:-0}" == "1" ]]; then
  echo "→ Kompiliere (Release, ohne Entwickler-Code)…"
else
  SWIFT_ARGS+=(-Xswiftc -DKNIPS_DEV)
  echo "→ Kompiliere (Release)…"
fi
if [[ "${UNIVERSAL:-0}" == "1" ]]; then
  SWIFT_ARGS+=(--arch arm64 --arch x86_64)
  # Die Universal-Ausgabe ist sehr lang: bei Erfolg nur Fehler/Warnungen zeigen, bei Misserfolg alles.
  # (Früher schluckte `… | grep … || true` hier Compilerfehler und baute mit einem alten Binary weiter.)
  LOG=$(mktemp -t knips-build)
  if ! swift build "${SWIFT_ARGS[@]}" >"$LOG" 2>&1; then
    cat "$LOG" >&2
    rm -f "$LOG"
    echo "✗ swift build (Universal) fehlgeschlagen." >&2
    exit 1
  fi
  grep -E "error|warning: unre" "$LOG" || true
  rm -f "$LOG"
else
  swift build "${SWIFT_ARGS[@]}"
fi
BIN="$(swift build "${SWIFT_ARGS[@]}" --show-bin-path)/Knips"
[[ -x "$BIN" ]] || { echo "✗ Binary fehlt: $BIN" >&2; exit 1; }

echo "→ Baue App-Bundle…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Knips"
cp Resources/Info.plist "$APP/Contents/Info.plist"
cp Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
# Schriften der Markensprache (Outfit, JetBrains Mono; OFL) — geladen über ATSApplicationFontsPath = Fonts.
ditto Resources/Fonts "$APP/Contents/Resources/Fonts"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD_NUMBER" "$APP/Contents/Info.plist"

# Sparkle (automatische Updates, MIT; Lizenztext daneben) nach Contents/Frameworks — der rpath
# @executable_path/../Frameworks steht in Package.swift. Knips ist nicht sandboxed: Die XPC-Dienste braucht Sparkle
# dann nicht (SUEnableInstallerLauncherService & Co. sind aus), Header und Module braucht zur Laufzeit niemand.
SPARKLE_SRC="$(dirname "$BIN")/Sparkle.framework"
[[ -d "$SPARKLE_SRC" ]] || { echo "✗ Sparkle.framework fehlt: $SPARKLE_SRC" >&2; exit 1; }
FW="$APP/Contents/Frameworks/Sparkle.framework"
mkdir -p "$APP/Contents/Frameworks"
ditto "$SPARKLE_SRC" "$FW"
for part in XPCServices Headers PrivateHeaders Modules; do rm -rf "${FW:?}/$part" "${FW:?}/Versions/B/$part"; done
cp Resources/Sparkle-LICENSE.txt "$APP/Contents/Resources/Sparkle-LICENSE.txt"
# libimagequant (Farbreduktion der Ausgabe „Automatisch“, statisch eingebunden): Lizenz liegt der App bei.
cp Resources/libimagequant-LICENSE.txt "$APP/Contents/Resources/libimagequant-LICENSE.txt"

# Weitergabe-Build: Debug-Symbole entfernen (wie Xcode bei Release-Archiven).
if [[ "${RELEASE:-0}" == "1" ]]; then strip "$APP/Contents/MacOS/Knips"; fi

echo "→ Signiere ($IDENTITY — $NAME)…"
# Von innen nach außen, ohne --deep: erst Sparkles Programme, dann das Framework, zuletzt die App.
codesign "${SIGN_NESTED[@]}" --sign "$IDENTITY" "$FW/Versions/B/Autoupdate"
codesign "${SIGN_NESTED[@]}" --sign "$IDENTITY" "$FW/Versions/B/Updater.app"
codesign "${SIGN_NESTED[@]}" --sign "$IDENTITY" "$FW"
codesign "${SIGN[@]}" --sign "$IDENTITY" "$APP"
codesign --verify --deep --strict "$APP"
echo "✓ $APP ($VERSION, Build $BUILD_NUMBER)"
