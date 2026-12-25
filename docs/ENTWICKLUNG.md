# Knips — Screenshot- und Bildschirmaufnahme-App für macOS

Screenshot- und Bildschirmaufnahme-App als native Swift-Menüleisten-App, macOS 14+.
Freie Software (GPL-3.0-or-later), Repo `github.com/patrickbirkholz0000/knips`. Für Nutzer: `README.md`,
für Beiträge: `CONTRIBUTING.md`, für Releases: `RELEASING.md`.

**Windows-Fassung** (Tauri 2 + Rust + React, 1:1 nach dieser App) liegt in `windows/` — eigene Anleitung
`windows/ENTWICKLUNG.md`; geprüft über die GitHub-CI `.github/workflows/windows.yml` auf echtem Windows.

## Bauen

```
scripts/install.sh          # baut, ersetzt /Applications/Knips.app, startet sie
scripts/build.sh            # nur build/Knips.app (Release, signiert)
swift build                 # nur kompilieren (Debug)
swift build -Xswiftc -DKNIPS_DEV   # dasselbe mit den Selbsttests (so baut `build.sh` eigene Builds)
swift scripts/make-icon.swift   # Icons und das Bild im Windows-Installer neu erzeugen
```

**Weitergeben:** siehe `RELEASING.md`. Release-Builds baut `scripts/package.sh` (aufgerufen von
`scripts/release.sh`) mit `RELEASE=1`: Developer-ID-signiert (Hardened Runtime, `Resources/Knips.entitlements`),
von Apple notarisiert, ohne Selbsttests/Test-Befehle (`#if KNIPS_DEV`), ohne Debug-Symbole, ohne Quelldatei-Namen
(`onMainActor` statt `MainActor.assumeIsolated`, kein `fatalError`/`try!`). Eigene Builds (`build.sh`, `install.sh`)
enthalten den Entwickler-Code weiterhin. Paket: → `build/Knips-<version>-<build>.dmg` (Universal, mit „Zuerst lesen.txt“,
ohne Aufnahmen/Einstellungen — die liegen nur in `~/Pictures/Knips`, `~/Library/Application Support/Knips`
und den Defaults).

**Signatur:** `build.sh` nimmt die jüngste gültige „Apple Development“-Identität (dafür muss Apples
Zwischenzertifikat WWDR G3 im Schlüsselbund liegen). Damit bleibt die Freigabe „Bildschirm- &
Systemaudioaufnahme“ über Updates hinweg erhalten. Ad hoc signiert müsste sie nach jedem Build neu erteilt werden.
Ad hoc (ohne Zertifikat, auch in der CI) lässt `build.sh` die Hardened Runtime weg: Sie verlangt, dass App und
eingebettete Frameworks dieselbe Team-ID tragen, sonst lädt macOS `Sparkle.framework` nicht und Knips startet nicht.

**libimagequant** (Farbreduktion der Ausgabe „Automatisch“, GPL v3 oder neuer): Fassung 2.18.0 liegt unverändert in
`Sources/CImageQuant` (eigenes Ziel in `Package.swift`, statisch eingebunden; Quelle und Prüfsumme in der dortigen
`README.md`). `build.sh` legt `Resources/libimagequant-LICENSE.txt` ins Bundle, „Über Knips“ zeigt sie.

**Sparkle** (automatische Updates, MIT, `Package.swift` mit fester Version): `build.sh` legt `Sparkle.framework` aus
dem SwiftPM-Build nach `Contents/Frameworks` (rpath `@executable_path/../Frameworks` in `Package.swift`), ohne
XPC-Dienste (Knips ist nicht sandboxed), Header und Module, dazu `Resources/Sparkle-LICENSE.txt`. Signiert wird von
innen nach außen, ohne `--deep`: `Autoupdate`, `Updater.app`, Framework (Hardened Runtime, Zeitstempel wie die App,
ohne die Entitlements von Knips), dann die App. Das Universal-Framework kommt fertig aus Sparkles XCFramework.
`swift build` allein ergibt ein Programm, das nur im Bundle startet.

## Prüfen ohne den Bildschirm zu übernehmen

`scripts/selftest.sh [<test> …]` startet alle Tests ohne Fenster gleichzeitig (4 auf einmal, etwa 15 s; `JOBS`,
`KNIPS_OUT`, `KNIPS_ARCH=x86_64`, `KNIPS_BIN`), jeder mit eigener Einstellungs-Domäne (`KNIPS_TEST_DOMAIN`). Tests, die Text lesen,
warten, bis ein Prozess allein die Texterkennung vorbereitet hat (`--selftest prepare`, beim ersten Mal bis zu 30 s): Fragen
mehrere Prozesse eines neuen Programms gleichzeitig danach, bekommen sie von macOS nur Fehler, und das bis zu ihrem Ende. Einzeln:

`build/Knips.app/Contents/MacOS/Knips --selftest <test> <ordner>` (läuft isoliert in `<ordner>/sandbox`; Einstellungen in der
Domäne `de.birkgroup.knips.sandbox` (`UserDefaults.knips`), die jeder Test zu Beginn leert — die echte Domäne
`de.birkgroup.knips` bleibt unberührt, Fensterpositionen werden in der Sandbox nicht gemerkt):

| Test | prüft |
|---|---|
| `render` | Renderer: alle Werkzeuge, Zensurstile, Zuschnitt → PNG |
| `detect` | Auto-Zensur (Vision + Muster) am Testbild; Pflicht: erfundener Stripe-Key und E-Mail in 1× und 2×, außerdem auf hohen (1400×7040, 1400×14080), breiten (7000×880) und 1×-Bildern (4K, Ultrawide) in jedem Fenster an der richtigen Stelle; „Text kopieren“ ohne doppelte Zeilen über Kachelnähte; jede Überschneidung mit Zensur oder gefüllter Form verdeckt |
| `ui` / `selection` | Karten, Einstellungen, Auswahl-Overlay offscreen; `selection` auch: Overlay vor dem Standbild durchsichtig und nur abgedunkelt (Deckkraft 0,4, nie schwarz), mit Standbild deckend (`ui-auswahl-vor-standbild.png`); gehaltene Leertaste schaltet nur einmal um, Wiederholung von ⏎ nimmt nichts auf, Ziehen mit halben Punkten ergibt einen Bereich auf ganzen Punkten |
| `placement` | Lage und Größe der Fenster, ohne sie zu zeigen: mittig wie bei macOS, aber auf dem Bildschirm mit der Maus; auf 1024 × 640 Punkten (MacBook mit „Größerer Text“, simuliert über `WindowPlacement.debugRoom`) passen Einstellungen, Verlauf, Editoren, Dialoge und Menü-Panel ganz auf den Bildschirm, eine gemerkte Lage bleibt, wo sie war; Knöpfe der Editoren lassen sich nicht stauchen. Bilder `klein-*.png` |
| `cards` | Klicks auf eine Karte als echte Mausereignisse: Fläche öffnet, jeder Knopf nur seine Aktion; Raster mit mehreren Spalten trifft die richtige Karte |
| `live [hell\|dunkel\|beide]` | Bild- und Video-Editor als echtes Fenster, 1 pt in der Bildschirmecke, per SCK fotografiert — je Darstellung breit, schmal (`EditorChrome.minWidth` 860 pt), Werkzeuge, Rahmen (+ Popover), Zuschneiden; einmal Zoom, schlaue Balken, ⌘⏎/⌘Z genau einmal, Klicks in Höhe der Titelleiste landen in der SwiftUI-Fläche (hitTest) |
| `settings [bereich,…]` | Einstellungsfenster je Bereich hell und dunkel (`einstellungen-<bereich>[-dunkel].png`), Start mit simuliertem Bereit-Check (`start-offen*.png` drei Schritte offen, `start-bereit*.png`) und Zählung der offenen Schritte, Darstellung System/Hell/Dunkel → `NSApp.appearance`, Kürzel-Eingabe (Hinweis während der Aufnahme; was aus einem Tastendruck wird: ⇧A, A, ↖ (`kVK_Home`), F5, ⌦, ⌘⌫ werden Kürzel, Esc bricht ab, ⌫/⇧⌫ entfernen; ↖, ⇧A und Esc als echte Eingabe über den Tastatur-Monitor, ohne Kürzel in der Sandbox; gespeichert ↖ und ⇧A mit Hinweis, `einstellungen-shortcuts-einzeltaste*.png`), Eintippen der Anzeigedauer, Datenschutz mit Statistik an/aus und „In Bildschirmübertragungen verbergen“ (alle Fenster `sharingType .none`, auch neue; ScreenCaptureKit bekommt das Fenster dann leer; aus → `.readOnly`); Dialoge Zustimmung (⏎ entscheidet nichts), Freigabe, Kürzel-Übernahme (`zustimmung*.png`, `freigabe*.png`, `kuerzel-uebernehmen*.png`, nur gezeigt — übernimmt nie) |
| `links` | Rückfrage vor knips://fullscreen/last/record immer (auch mit fremdem `linkCaptureWithoutConfirm` in den Defaults), Esc/Schließen/Abbrechen = nichts, ⏎ erst nach der Schutzzeit (beginnt bei jedem Zeigen neu), weitere Links verfallen ohne das Fenster nach vorn zu holen, Absender in der Rückfrage (echtes GURL-Apple-Event an sich selbst → „Knips“), Stoppen und eigener Test-Kanal direkt, Link-Aufnahmen mit Quelle `.link`, Rückfrage „Text kopieren?“, Overlay per Link: ⏎ und Klick erst nach der Schutzzeit (nur Modell und Ansicht, nie auf dem Bildschirm). Aufnahmen sind durch eine Liste ersetzt, nimmt nie auf. Bilder hell und dunkel: `link-rueckfrage-*.png`, `link-text-kopieren*.png`, `link-schutzzeit.png` (Primärknopf noch blass, Fortschritt darunter), `link-einstellungen-datenschutz.png` |
| `update [<feed-ordner>]` | Automatische Updates: Sperren (Selbsttest, Sandbox, CI, eigener Build ohne `KNIPS_UPDATE_FEED`; im Release wirkt `KNIPS_UPDATE_FEED` nicht), Zeitplan (erste Prüfung nach 5 min, höchstens alle 24 h), Einstellung bleibt gespeichert, Info.plist (Feed, `SUPublicEDKey`, Prüfung vor dem Entpacken, keine ATS-Ausnahme), Sparkle im Bundle ohne XPC-Dienste, alle Delegate-Methoden vorhanden, Texte. Ende zu Ende nur über `scripts/update-test.sh` (siehe „Updates“) |
| `update-installed <ordner> <app> <build>` | Beobachter für `scripts/update-test.sh`: keine Fenster der Testkopie und ihrer Helfer, Build N+1 nach dem Beenden an derselben Stelle, Installer beendet, kein Neustart, Code-Signatur streng gültig |
| `telemetry [live]` | Nutzungsstatistik: Sperren (Selbsttest/Sandbox/CI/Entwickler-Build), Payload (genau die Vertragsfelder, Allowlist, Deckel), Zustimmung → Zählen → Senden an lokalen Server (127.0.0.1) → Abmelden; Zähler bleiben nach Fehlern. `live` schickt zusätzlich einen echten Ping (nur mit `KNIPS_TELEMETRY=1`, Kanal `dev`) |
| `output` | Ausgabe 1× + PNG/JPEG, Rahmen, Speichern aus dem Editor, „Text kopieren“ ohne Zensiertes (Karte; Editor mit Zuschnitt und angeschnittenem Schlüssel), Zwischenablage nach Zensieren + „Fertig“ = zensierte Fassung, fremder Inhalt bleibt, Link-Aufnahme ohne Zwischenablage, `knips://pin` lädt keine http-Adresse (private `NSPasteboard` über `Clipboard.testPasteboard`); Ausgabe „Automatisch“: Schrift und Flächen in voller Auflösung mit Farbtabelle und 144 dpi (Abstand zum Original ≥ 40 dB), Foto → Rückfall auf Bildschirmgröße, durchsichtige Ecken bleiben, 1×-Bildschirm und JPEG unverändert, Original bleibt verlustfrei, Eintrag nach dem Rückfall nachgezogen, Speichern aus dem Editor; Pixel der Ausgabe: Retina → 1× ist genau das Mittel aus 2×2 Pixeln, deckende Bilder ohne Alphakanal (Pixel unverändert), durchsichtige Ecken bleiben bzw. werden im JPEG weiß, Retina-Ausgabe mit 144 dpi, Anpinnen aus der Zwischenablage in der gemeinten Größe; Bild-Editor: „Widerrufen“ ohne leere Schritte, verirrter Klick lässt „Wiederholen“ stehen, gehaltenes Esc |
| `import` | Fremde Bilder ohne Fenster: PNG, TIFF, GIF, BMP, HEIC und JPEG in allen acht EXIF-Lagen stehen nach dem Öffnen aufrecht, ebenso aus der Zwischenablage (auch wenn dort nur JPEG liegt); kaputte Datei → Fehler ohne Eintrag; verschobene oder gelöschte Datei: Kopieren, Text kopieren, Anpinnen und „Im Finder zeigen“ sagen es, die Zwischenablage bleibt, Speichern im Editor legt sie neu an; „Letzter Bereich“ trifft nach einem Wechsel der Auflösung dieselbe Stelle oder gilt nicht mehr |
| `track` | Mitlaufender Zensurbalken in scrollendem Video (Texterkennung prüft jeden Zeitpunkt) |
| `stitch` | Scroll-Screenshot: Ausschnitte → exakt das Originalbild (Pixelvergleich); nur neue Zeilen im Speicher, Obergrenze, Anhängen und Zusammensetzen gleichzeitig, Nachzügler einer beendeten Aufnahme landen nie in der nächsten |
| `safety` | Nichts geht unzensiert hinaus, nichts geht verloren (ohne Fenster, private Zwischenablage): „Kopieren“, „Fertig“ und Schließen warten auf die laufende Auto-Zensur; Texterkennung gescheitert → Warnung, nichts kopiert, „Text kopieren“ in Editor und Karte sagt „Text nicht lesbar“ statt „Kein Text gefunden“; Klick auf Text und gezogene Balken, bevor der Text erkannt ist (`debugHoldText`), auch nach „Widerrufen“; Beenden mit offenem Bild- und Video-Editor (zensierte Fassung in der Datei, Abfrage beim Video, Export wird nicht abgeschnitten); Video: gescheiterte Auto-Zensur und gescheitertes Speichern kopieren nichts, Löschen während des Speicherns, „Abbrechen“ ohne halbe Dateien, kein zweites Schreiben ohne Änderung; Auto-Zensur findet eine Adresse, die als einzige neue Zeile in stehendem Bild erscheint; Ablageordner gesperrt → Standardordner → Original in Knips, nächster Start legt es ab; Video ohne Eintrag und Aufnahme ohne Abschluss werden gerettet; Bild ohne Eintrag kommt mit seiner Aufnahmezeit zurück (ohne Platz erst beim nächsten Start), ein schon bearbeitetes bleibt in Knips; Ablageordner verschwindet vor „Fertig“ → Standardordner, nur gelöscht → neu angelegt; H.264-Größe höchstens 4096×2304 Pixel; kein Videobild wird gestaucht; der Encoder dieses Macs nimmt jede Größe an, auch 16 × 16 und 4096 × 16 |
| `robust` | Ablage und Abläufe ohne Bildschirm: JPEG über 65 535 px → PNG, Ausweichordner bei nicht erreichbarer Ablage, Schreibfehler werden gemeldet, Aufräumen (Frist, `$TMPDIR/Knips`), Beenden wartet auf Schreibvorgänge; Aufnahme-Zustände mit einer Attrappe (belegt ab dem Start, Abbruch während Start/Countdown, Schreibfehler am Anfang, mittendrin und beim Abschließen, Volume fast voll, Auflösung ändert sich mittendrin, Beenden während der Aufnahme); dauert das Speichern länger als eine Sekunde, steht „Video wird gespeichert …“ da, bis es fertig ist; zwei Auslöser kurz nacheinander für „Bildschirm“ und „Letzter Bereich“ ergeben eine Aufnahme (Standbild aus dem Speicher, `CaptureCoordinator.debugStill`) |
| `ocr-bench` | Tempo und Trefferzahl der Texterkennung auf Testbildern im Speicher (4K/5K 2× und 1× textreich, hohe/breite Bilder, ohne Text) |
| `menu` / `history` | Menü-Panel (auch mit Hinweis auf ein Update: `menu-update.png`, `menu-update-verfuegbar.png`) und Verlauf-Fenster (Verlauf leer und mit Video, Maus über der neuesten Karte, hell und dunkel; leerer Filter) |
| `chrome` | Schwebeflächen ohne Bildschirm (Aufnahme-Attrappe): Aufnahme-Leiste (ohne Ton, Mikrofon, Computerton, beides), Countdown, Scroll-Leiste, Hinweise (HUD), Pin-Steuerung, Rahmen, Hinweiszeilen des Overlays, Menü während eines Videos — je über heller App und dunklem Grund |
| `perf` / `record-bench` | Zeiten (Overlay, Speichern, Texterkennung) und Video-Varianten |
| `video` | Video-Zensur mit Zeitbereich, Kürzen, MP4- und GIF-Export, Auto-Zensur im Video |
| `audiomix [lang]` | Ton ohne Bildschirm und ohne Mikrofon: sanfter Begrenzer, Mono fürs Mikrofon aus Kanal 1 und 2 (Float32, Int16, Int24, Int32, verschränkt oder nicht), `AudioFeed` (Lücken mit Stille, Überlappung abgeschnitten, Warteschlange, wenn der Writer nicht bereit ist), Mischung zu genau einer Tonspur mit Einsätzen auf 20 ms genau und Bild per Passthrough, Mikrofon ohne einen einzigen Block, Pegel, Frist beim Beenden. `lang`: 30-Minuten-Aufnahme (gibt die Dauer des Mischens aus, prüft Länge, Pegel und den Einsatz nach 1780 s); mit `KNIPS_TEST_KEEP=1` bleiben die Dateien liegen |
| `capture` / `record 3 [ton] [mikro] [behalten]` | echte Aufnahme — gibt nur Maße/Dauer aus, speichert keine Inhalte. `ton` nimmt den Computerton auf, `mikro` das Mikrofon (nur wenn schon erlaubt, fragt nie); dann auch Zahl der Tonspuren (Fehler, wenn nicht genau eine), Pegel je 0,5 s und Spitze. `behalten` lässt Video und Zwischendatei mit getrennten Spuren (`*.spuren.mp4`) im Ordner, etwa für `ffprobe`. `capture` prüft außerdem, dass eigene Fenster nie im Standbild landen, auch wenn ScreenCaptureKit Knips noch nicht führt (Probe 6 pt Magenta unten links, angelegt vor der Abfrage, gezeigt danach; Gegenprobe ohne Ausschluss) |

Aus dem Terminal gestartet erbt das Binary dessen Bildschirm-Freigabe. Ohne sie scheitern `live`, `settings`, `cards`, `menu`,
`history` und `links` am ersten Fensterbild („Start des Streams … fehlgeschlagen“). End-to-End mit laufender App:
`KNIPS_TEST_DIR=<ordner> build/Knips.app/Contents/MacOS/Knips &`, dann `open knips://debug-sample`,
`open knips://fullscreen`, `open knips://debug-snapshot` (fotografiert nur eigene Fenster).
**Achtung:** `knips://fullscreen` nimmt einen echten Screenshot auf (über einen Link erst nach der Rückfrage; in die
Zwischenablage kommt er weder per Link noch in der Sandbox).

Testbild-Geheimnisse sind erfunden. Den Stripe-Schlüssel (`SelfTest.sampleStripeKey`) nie als ein Literal
`sk_` + `live_…` schreiben, sondern zusammengesetzt — sonst schlagen Secret-Scanner (GitHub-Push-Schutz) an.

Fensterbilder entstehen hell und dunkel (`<name>.png`, `<name>-dunkel.png`, gesetzt über `NSApp.appearance`);
`KNIPS_TEST_APPEARANCE=light|dark` beschränkt auf eine Darstellung, `KNIPS_TEST_WINDOW_HEIGHT=1400` zeigt in `settings`
ganze Seiten.

SwiftUI rendert nicht über `cacheDisplay` in Fenstern — für Editor-Prüfungen `live` nehmen.
Seit macOS 14 clippen NSViews nicht mehr: eigene `draw(_:)` immer auf `bounds` begrenzen
(`clipsToBounds = true`), sonst übermalt die Fläche Nachbar-Views.

## Ablage

Ausgabe standardmäßig **„Automatisch“** als PNG (Einstellungen → Export; daneben Bildschirmgröße 1× und Retina 2×,
beide verlustfrei, und JPEG). „Automatisch“ (`ExportSize.auto`, `AppSettings.outputPromise`): Auf Retina-Bildschirmen
bleibt die volle Auflösung, die Farben werden auf höchstens 256 reduziert und als PNG mit Farbtabelle geschrieben
(`Support/PalettePNG.swift`: libimagequant 2.18.0 aus `Sources/CImageQuant`, eigener PNG-Schreiber mit zlib,
Farbraum, 144 dpi und Durchsicht). Reichen 256 Farben nicht, ohne dass man es sähe (`PalettePNG.minQuality` 85:
Fotos, Videobilder), oder ist das Bild größer als 40 MP, wird es Bildschirmgröße in allen Farben wie bisher. Was es
wurde, steht erst nach dem Kodieren fest — `ImagePromise.adaptive`; die Maße des Eintrags zieht
`CaptureStore.settleOutput` nach. Auf 1×-Bildschirmen und für JPEG ändert sich nichts. Wer den früheren Schalter
selbst gestellt hatte, behält seine Wahl (`exportAtScreenSize` → `exportSize`).

Gemessen 13.11.2026 an 80 echten Aufnahmen (M4): 76 in voller Auflösung, 4 Rückfall. Zusammen 32,5 MB — die
1×-Ausgabe bis 1.0.2 brauchte 39,6 MB, Retina verlustfrei 93,1 MB. Abstand zum Original im Mittel 56 dB, nie unter
40 dB. Zeit im Hintergrund: Ausschnitt im Mittel 0,15 s, 4K-Vollbild 0,5–0,8 s.
Das Original in `items/<uuid>/original.png` bleibt immer in voller Auflösung; der Editor arbeitet darauf
und schreibt beim Speichern wieder die verkleinerte Fassung (`AppSettings.outputPromise`).

Retina → 1× ist genau die Hälfte: Jedes Pixel ist das Mittel seiner 2×2 Pixel (`ImageIOHelper.halved`, wie die
Windows-Fassung). Die allgemeine Interpolation von Core Graphics („.high“) legte Säume um Schrift und ließ feine Linien
verlaufen. Deckende Bilder werden als RGB statt RGBA geschrieben (`withoutUnusedAlpha`), Retina-Ausgaben tragen 144 dpi
(`ImagePromise.pointScale`) — Vorschau, Mail und Pages zeigen sie dann so groß wie auf dem Bildschirm; „Anpinnen“ aus
der Zwischenablage liest dieselbe Angabe. Gemessen 13.11.2026 an 40 echten Aufnahmen (12 davon 4K-Vollbild): 1×-PNG
19,6 → 14,2 MB (−27 %) und näher am Original (PSNR gegen das Retina-Bild 28,4 → 29,4 dB), Retina-PNG 52,8 → 45,4 MB.
Andere Faktoren und ungerade Maße (Fensteraufnahme mit halben Punkten) gehen weiter über die Interpolation.

- Sichtbare Dateien: `~/Pictures/Knips` (einstellbar). Dort liegt immer die **gerenderte** Fassung,
  also bereits zensiert. Herausziehen/Kopieren gibt nie das Original weiter.
- Zwischenablage: Knips merkt sich, welche Aufnahme es zuletzt hineingelegt hat (`Clipboard`, über `changeCount`).
  Speichert der Editor diese Aufnahme und hat seitdem niemand etwas anderes kopiert, ersetzt er sie durch die neue
  (zensierte) Fassung — ⇧⌘4 kopiert ja sofort das Original. „Text kopieren“ im Editor erkennt den Text auf dem
  gerenderten Bild (Zuschnitt, Zensur), wie die Karte.
- Originale + Bearbeitungsstand (JSON): `~/Library/Application Support/Knips/items/<uuid>/`.
  Nur damit lässt sich eine Zensur wieder aufheben. Wird nach 30 Tagen aufgeräumt (beim Start und alle 6 h,
  `CaptureStore.purgeExpired`); Reste in `$TMPDIR/Knips`, an denen seit 1 h nichts geschrieben wurde, ebenso.
- Ablageordner nicht erreichbar (Netzlaufwerk, keine Schreibrechte) → `~/Pictures/Knips` mit Hinweis.
  Schreibfehler werden gemeldet (Dialog, danach höchstens alle 10 s), nie verschluckt. JPEG über 65 535 px
  je Kante → PNG. Videos werden im Hintergrund in die Ablage kopiert.
- Scroll-Screenshots behalten nur die neuen Zeilen, höchstens 60 000 px hoch (`ScrollStitcher.maxHeight`,
  dann Hinweis in der Leiste). Bilder, die nach „Fertig“ zurückkommen, werden verworfen (Sitzungsnummer).
- Beenden während einer Aufnahme oder eines Schreibvorgangs (`QuitGuard`): Video bzw. Scroll-Screenshot wird
  gespeichert, offene Schreibvorgänge abgewartet, höchstens 10 s. Das Mischen der Tonspuren hat davon 6 s;
  reicht das nicht, bleibt das Video mit getrennten Spuren. Offene Bild-Editoren speichern dabei wie beim Schließen
  (`EditorWindowController.saveAllForQuit`), für Videos mit ungespeicherter Zensur fragt Knips; ein Video, das gerade
  geschrieben wird, darf länger als 10 s dauern. Schlägt das Speichern fehl, bleibt Knips offen.
- Videos kommen in einer Reihenfolge in die Ablage, bei der ein Absturz nichts kostet: Original nach `items/<uuid>/`
  (Umbenennung), `item.json`, dann Link oder Kopie in den Ablageordner (erst unter verstecktem Namen, dann
  umbenannt). Geht der Ablageordner nicht, kommt es nach `~/Pictures/Knips`; geht auch das nicht, zeigt der Eintrag auf
  das Original (`isUnplaced`), und der nächste Start versucht es noch einmal. Originale ohne lesbaren Eintrag holt der
  Start zurück, statt sie zu löschen; klappt das gerade nicht, beim nächsten Mal. War die Aufnahme schon bearbeitet, bleibt
  das Original in Knips: Es ist unzensiert, und die zensierte Fassung liegt längst im Ablageordner.
- Bilder: Scheitert das Schreiben (Laufwerk voll oder abgezogen), kommt die Datei nach `~/Pictures/Knips`, mit Hinweis
  (`CaptureStore.divert`). Beim Speichern im Editor nur, wenn der ganze Ordner fehlt. Lässt sich bloß die Datei nicht
  ersetzen, bleibt es ein Fehler, sonst läge dort unbemerkt die alte Fassung. Karten und Editoren halten eine Kopie des
  Eintrags; wo die Datei wirklich liegt, sagt `CaptureStore.current`.
- Der Recorder schreibt alle 5 s einen lesbaren Zwischenstand (`movieFragmentInterval`). Bleibt nach einem Absturz eine
  `aufnahme-*.mp4` im Temp-Ordner, legt der nächste Start sie ab („Unterbrochene Aufnahme gerettet“). Nach dem Stopp
  ist die Datei eine gewöhnliche MP4 ohne Fragmente (gemessen 25.12.2026).
- Schreibfehler während der Aufnahme oder beim Abschließen (`RecordingController.salvage`): Knips behält, was bis zum letzten
  Zwischenstand lesbar ist. Gemessen 25.12.2026 auf einem kleinen Volume, das beim Schreiben volllief: 20,0 von 24,8 s. Auf
  einem ganz vollen APFS-Volume scheitert sogar das Umbenennen; solche Dateien bleiben im Temp-Ordner, bis wieder Platz ist
  (`Rescue.waiting`, versucht wird es beim Start und alle 6 h). Damit es nicht so weit kommt, beginnt unter 300 MB freiem
  Platz keine Aufnahme, und eine laufende endet von selbst (`lowOnSpace`, alle 2 s, zählt mit, was macOS selbst freiräumt).

## Bildschirmvideos: Größe und Auflösung

- Videos haben gerade Kanten. Bei ungeraden Maßen fällt die letzte Spalte oder Zeile weg (`RecordingController.fit`): Aus
  701 × 501 pt werden 700 × 500 Pixel. Bis 1.0.2 wurde stattdessen das ganze Bild um ein Pixel gestaucht, dadurch war jede
  Schrift darin weich.
- Ändert sich die Auflösung während der Aufnahme (Spiel, Beamer, Systemeinstellungen), folgt ein Video vom ganzen
  Bildschirm (`RecordingSession.follow`; bei anderem Seitenverhältnis mittig auf Schwarz). Ein Bereich läuft weiter, solange er
  noch ganz auf den Bildschirm passt, sonst endet die Aufnahme mit Meldung und ist gespeichert.
- „Letzter Bereich“ merkt sich die Stelle ab der oberen linken Ecke des Bildschirms. Passt er nicht mehr ganz darauf, sagt Knips
  das und öffnet die Auswahl.

## Ton in Bildschirmvideos

Standard: Computerton an („Computerton aufnehmen“, `recordingSystemAudio`), Mikrofon aus. Beide Schalter stehen in
den Einstellungen unter Bildschirmaufnahme → Ton, die Leiste zeigt während der Aufnahme je Quelle ein Symbol.

- ScreenCaptureKit liefert den Computerton (`capturesAudio`, 48 kHz Stereo, `excludesCurrentProcessAudio`: Töne von
  Knips fehlen) und ab macOS 15 das Mikrofon (`captureMicrophone`) als getrennte Puffer. Auf macOS 14 gibt es nur den
  Computerton (`ScreenRecorder.audioSources`).
- Mit einer Quelle schreibt der Recorder sie direkt als einzige Tonspur. Mit beiden schreibt er zwei Spuren in
  `<name>.spuren.mp4` (Mikrofon Mono AAC 128 kbit/s, Computerton Stereo 192 kbit/s). Nach dem Stopp mischt
  `AudioMixdown` sie zu einer Stereo-Spur (AAC 192 kbit/s) und übernimmt das Bild unverändert. Grund: QuickTime
  und Browser spielen nur die erste Tonspur. Scheitert das Mischen, wird die Zwischendatei zum Video, es geht
  nichts verloren.
- Pegel: Summe beider Quellen mit Lautstärke 1, darüber ein sanfter Begrenzer (unverändert bis 0,8, darüber `tanh`
  bis höchstens 0,95). Mit der Decke 1,0 kam die Spitze nach AAC auf 1,019, mit 0,95 auf 0,982.
- Gleichlauf: Der Writer reiht AAC-Blöcke lückenlos aneinander und übergeht Lücken in den Zeitstempeln. Ohne
  Ausgleich rutschte der Computerton nach einer Pause nach vorn. `AudioFeed` legt deshalb jeden Block an die
  Stelle seines Zeitstempels: Lücken über 10 ms füllt es mit Stille, Überlappung schneidet es ab. Ist der Writer
  nicht bereit, warten Blöcke in einer Warteschlange (höchstens 50, dann fällt der älteste weg und wird
  protokolliert). Ohne Warteschlange setzte der Ton nach 30 Minuten 42,5 ms zu spät ein.
- Mikrofon: Mono aus dem Mittel von Kanal 1 und 2. Beim Umwandeln auf Mono summiert der Writer alle Kanäle;
  ein USB-Audio-Interface mit 14 Kanälen kam damit 4- bis 5-fach zu laut an.
- Encoder-Qualität „niedrig“: 30 Minuten mischen in 4 s statt 17 s, Sprache bei 192 kbit/s mit 38 statt 42 dB Abstand
  zum Original. Gemessen 10.12.2026 (M5 Pro): Stopp mit Mischen bei kurzen Aufnahmen 0,06–0,08 s. Ältere Macs brauchen
  länger. Nach einer Sekunde sagt deshalb ein Hinweis, worauf man wartet (`HUD.during`), auch wenn die Ablage auf einem
  langsamen Laufwerk liegt.
- ScreenCaptureKit nimmt Ton aus Apps auf (Browser, Calls, auch wenn sie erst während der Aufnahme starten), aber
  keine Kommandozeilen-Programme wie `say` oder `afplay`, die nach dem Start der Aufnahme loslegen. Zum Prüfen
  einen Ton im Browser abspielen.
- Ohne Kopfhörer nimmt das Mikrofon die Lautsprecher mit; im Video ist der Ton der Gegenseite dann doppelt.

## Zensur ist fertig, bevor etwas hinausgeht

Auto-Zensur, ein Klick auf Text und das Anpassen gezogener Balken brauchen die Texterkennung. Solange davon etwas läuft
(`EditorModel.isCensoring`), warten Kopieren, Fertig, Schließen, Anpinnen und „Text kopieren“
(`EditorWindowController.perform`); neben „Suche nach sensiblen Daten …“ steht dann, was danach kommt. Scheitert die
Texterkennung, sagt Knips das („Text nicht lesbar“), und die wartende Aktion läuft nicht von allein. Früher schloss
„Fertig“ das Fenster sofort, und gespeichert war das Bild ohne die gesuchten Stellen.

Im Video vergleicht die Auto-Zensur aufeinanderfolgende Bilder Punkt für Punkt auf 512×288 (`FrameSignature`) und liest nur
veränderte. Der frühere Mittelwert auf 32×18 übersah eine einzelne neue Zeile (Abweichung 0,07 bei Grenze 1,5).
Gespeichert wird der Stand beim Klick auf „Fertig“ (`frozenState`); wer währenddessen weiterarbeitet, ändert erst das
nächste Speichern, und das Schließen fragt danach. „Abbrechen“ neben dem Fortschritt beendet Auto-Zensur, Folgen, GIF und
Speichern. Scheitert der Vorgang, auf den „Fertig“ oder „Kopieren“ wartet, oder wird er abgebrochen, passiert nichts weiter
(`waitUntilIdle`): Sonst ginge das Video ohne die gesuchten Zensuren hinaus.

macOS bereitet die Texterkennung für jedes Programm einmal vor: Unter macOS 27.3 (M5 Pro) dauerte die erste Erkennung nach
dem Installieren 24–33 s, nach einer Aktualisierung 4 s, danach 0,1–0,2 s. `TextRecognizer.prepareOnce` erledigt das 6 s nach dem
Start mit einem kleinen Bild im Hintergrund, einmal je Build und macOS-Version (`textRecognitionPrepared`). Liest macOS gar
nichts, sagt „Text kopieren“ das („Text nicht lesbar“) statt „Kein Text gefunden“ (`TextLayout.text(of:)`).

## Nutzungsstatistik (Opt-in)

Vertrag v1 (gleich für Windows und den Worker `knips.velno.ai`): `Support/Telemetry.swift`. Beim ersten Start fragt
`ConsentWindowController` — erst nach Freigabe-Fenster und Kürzel-Rückfrage, nie gleichzeitig; Schließen ohne Wahl = Nein,
beim nächsten Start erneut. Umschalten in Einstellungen → Datenschutz. Gezählt wird nur über `Telemetry.count(.ereignis)`
an den Aufrufstellen (24 erlaubte Namen in `TelemetryEvent`; `export_png/jpeg` = Speichern im Bild-Editor,
`export_mp4` = Video mit Zensur/Kürzung gespeichert, `copy_image` nur bei Bildern, `drag_out` = Ziehen beginnt), gesendet höchstens alle 24 h (Prüfung 30 s nach Start, dann
alle 6 h), 10 s Zeitlimit; Fehler → Zähler bleiben. Zustand in den UserDefaults: `telemetryConsent`, `telemetryInstallID`,
`telemetryCounts`, `telemetryLastSent` — in der Test-Sandbox in der Domäne `de.birkgroup.knips.sandbox`. Nie gefragt,
gezählt oder gesendet in Selbsttests, Sandbox (`KNIPS_TEST_DIR`) und CI. Eigene Builds (`KNIPS_DEV`) senden nur mit
`KNIPS_TELEMETRY=1` (Kanal `dev`); `KNIPS_TELEMETRY_URL` ersetzt den Endpunkt — nur in eigenen Builds, im Release wirkungslos.

## Updates (Sparkle)

Feed `https://github.com/patrickbirkholz0000/knips/releases/latest/download/appcast.xml` (`SUFeedURL`), je Release ein
eigenes `appcast.xml` (`scripts/appcast.sh`, aufgerufen von `scripts/release.sh`); Entwürfe zählen nicht als `latest`.
Jedes DMG ist EdDSA-signiert (`SUPublicEDKey`), Sparkle prüft die Signatur vor dem Entpacken
(`SUVerifyUpdateBeforeExtraction`) und danach die Code-Signatur der neuen App. Schlüssel und Release: `RELEASING.md`,
Einrichtung 5.

Ablauf (`Support/Updates.swift`): Knips plant selbst (`SUEnableAutomaticChecks` = false): erste Prüfung 5 min nach dem
Start, dann stündlich nachsehen, ob die letzte Prüfung (`SPUUpdater.lastUpdateCheckDate`) 24 h her ist. Gefunden wird
im Hintergrund geladen (`SUAutomaticallyUpdate`), geprüft und für das Beenden vorbereitet; Sparkle installiert, sobald
Knips beendet ist — `applicationShouldTerminate` wartet vorher auf `QuitGuard` (Aufnahme, Scroll-Screenshot,
Schreibvorgänge). Sofort geht es über „Neu starten und aktualisieren“ (`immediateInstallationBlock`), gesperrt solange
`QuitGuard.needsTime`, zur Sicherheit verschiebt `shouldPostponeRelaunchForUpdate` den Neustart. Einstellung
„Automatisch aktualisieren“ (`updateAutomatically`, Standard an): aus = keine Prüfung im Hintergrund, „Jetzt nach
Updates suchen“ geht weiter und lädt ein gefundenes Update gleich.

Oberfläche: Sparkles Fenster erscheinen nie. `UpdateDriver` (eigener `SPUUserDriver`) meldet jeden Schritt an
`Updates` (`UpdateState`: Suche, Laden mit Fortschritt, Prüfen, verfügbar, bereit, Installieren); angezeigt wird es auf
„Über Knips“ (Abschnitt „Updates“ mit Knopf je Zustand, Version, letzte Prüfung, Sparkle mit Lizenz) und, sobald es
etwas zu tun gibt, als leiser Hinweis im Menü-Panel über dem Fuß („Knips 1.0.2 ist bereit“, Knopf „Neu starten“).
Begründung: Knips ist eine Menüleisten-App ohne Dock-Symbol — ein aufspringendes Fenster bei einer Prüfung im
Hintergrund stört mitten in fremden Apps, und Sparkles Standardfenster passen nicht zur Markensprache. Ein eigener
Treiber für beide Wege (automatisch und von Hand) hält alles an einer Stelle und lässt sich ohne Fenster testen.

Datenschutz: Die Anfragen tragen nur `User-Agent: Knips` und `Accept-Language: *` (keine Version, keine Sprache), kein
Systemprofil, keine Cookies (`HTTPCookieStorage.shared.cookieAcceptPolicy = .never`; GitHub setzt beim Weiterleiten
welche). GitHub sieht die IP-Adresse. Sparkle merkt sich `SULastCheckTime` u. a. in den Defaults von Knips und lädt nach
`~/Library/Caches/de.birkgroup.knips/org.sparkle-project.Sparkle`.

Sperren: nie in Selbsttests, Sandbox (`KNIPS_TEST_DIR`) und CI; eigene Builds (`KNIPS_DEV`) nur mit
`KNIPS_UPDATE_FEED=<url>` (Testkanal: HTTPS oder HTTP auf 127.0.0.1/localhost), sonst ersetzte sich ein Entwickler-Build
durch das Release. Im Release wirkt `KNIPS_UPDATE_FEED` nicht. Gesperrt entsteht kein `SPUUpdater`. Für HTTP auf
diesem Mac braucht es keine ATS-Ausnahme; die Info.plist hat keine.

**Ende-zu-Ende-Test** `scripts/update-test.sh [<ausgabeordner>]` (`SKIP_BUILD=1` nimmt `build/Knips.app`, `KEEP=1` lässt
den Temp-Ordner stehen): zwei Testkopien von `build/Knips.app` in einem Temp-Ordner, alt (Build N) und neu (Build N+1),
mit der Kennung `de.birkgroup.knips.aktualisierungstest` (eigene Defaults, Caches, Installer — nie die echte App oder
`de.birkgroup.knips`) und einem Wegwerf-Schlüssel (`scripts/update-signature.swift new-key`; der echte Schlüssel bleibt
unberührt). Die neue kommt wie bei `package.sh` in ein DMG, `sign_update` signiert es, `update-signature.swift verify`
prüft gegen die alte App, `appcast.sh` schreibt die Feeds (richtig, falsch signiert, gleiche, ältere Version). Die alte
Fassung läuft mit `--selftest update <ordner> <feed>`: lokaler Server, dann Gegenproben — Einstellung aus (keine
Anfrage), gleiche und ältere Version (nichts geladen, höchstens eine Prüfung in 24 h), falsche Signatur im Hintergrund
und von Hand (geladen, abgelehnt, Hinweis in den Einstellungen) — und zuletzt das richtige Update: im Hintergrund
geladen, geprüft, bereit; Anfragen ohne Version, Sprache und Cookies. Dann beendet sie sich. Nebenher wartet
`--selftest update-installed` aus `build/Knips.app`, bis Build N+1 an derselben Stelle liegt: kein Fenster der Testkopie
oder von Sparkle während des ganzen Laufs, kein Neustart, Installer beendet, Code-Signatur streng gültig; zum Schluss
`codesign --verify --deep --strict`.

## Bedienung

Kürzel wie macOS (änderbar): ⌘⇧4 Bereich · ⌘⇧3 Vollbild · ⌘⇧5 Aufnahme starten/stoppen · ⌘⇧2 Fenster.
Kollidieren sie mit eingeschalteten macOS-Kürzeln, fragt Knips einmal beim Start, ob es sie übernehmen darf
(`SystemShortcuts.takeOver`: schreibt `com.apple.symbolichotkeys`, lädt per `activateSettings -u` neu;
rückgängig in Einstellungen → Tastaturkurzbefehle).
Festlegen in Einstellungen → Tastaturkürzel: Unter dem Kürzel steht, solange Knips wartet, „Taste oder Kombination
drücken. Esc bricht ab, ⌫ entfernt.“ Jede Taste taugt, auch allein (↖, „A“, ⇧A, F5, ⌦; `HotkeyRecorderState.outcome`),
nur Esc und ⌫ (ohne ⌘/⌥/⌃) bleiben Abbrechen und Entfernen. Carbon registriert sie mit Modifiern 0 wie jede Kombination,
und macOS gibt den Tastendruck dann nicht an die App im Vordergrund weiter. Liegt danach eine Taste zum Tippen oder
Navigieren allein auf einem Kürzel (`KeyCombo.isTypingKey`: Buchstaben, Ziffern, Zeichen, Leertaste, ↩, ⇥, ↖, ↘, ⇞, ⇟,
Pfeile, ⌦, Ziffernblock, auch mit ⇧), steht darunter als Hinweis (Info-Symbol in Königsblau, kein Fehler) „↖ wirkt jetzt
überall – in anderen Apps geht ↖ dann nicht mehr.“ Klappt die Registrierung nicht, steht dort wie bei Kombinationen
„Schon von einer anderen App belegt“.
Karten unten links: Klick irgendwo auf die Karte öffnet sie (Bild-/Video-Editor, GIF in der Standard-App), die Knöpfe
darauf haben Vorrang. Ausblenden nach frei wählbaren Sekunden (1–3600, `quickAccessAutoHide` + `quickAccessSeconds`,
alter Schlüssel `quickAccessAutoClose` wird beim Start übernommen); unter der Maus nie.
Ist die Spalte bis zur Bildschirmhöhe voll, stapeln sich neue Karten rechts daneben weiter (`QuickAccessController.grid`,
`cardOrigin`; 2048×1028-pt-Bildschirm: 6 hoch, 8 Spalten). Erst wenn auch die Breite voll ist, fällt die älteste weg.
Gerechnet wird mit dem Bildschirm, wie er jetzt ist, auch wenn die Aufnahme vor einem Wechsel der Auflösung begann.
Zensur: Standard „Balken“, Editor startet mit dem Zensur-Werkzeug. Auto-Zensur-Knopf ist standardmäßig aus.
Im Overlay: Leertaste = Fenstermodus, ⏎ = ganzer Bildschirm, Esc = Abbruch, ⇧ = Quadrat. Tastenwiederholungen zählen
nicht (`handleKey(_:isRepeat:)`): Eine etwas länger gehaltene Leertaste schaltete sonst hin und zurück. Gezogen wird
auf ganzen Punkten — Rahmen, Größenangabe und Datei stimmen überein, und die 1×-Ausgabe bleibt eine genaue Hälfte.
„Ganzer Bildschirm“ und „Letzter Bereich“ nehmen einen zweiten Auslöser erst an, wenn die laufende Aufnahme fertig ist.
In den Editoren gilt dasselbe für gehaltene Tasten: Esc, ⏎ und (im Video-Editor) die Leertaste wirken einmal je Druck.
URL-Befehle: `knips://area|window|fullscreen|record|last|text|scroll|pin|menu|history|settings` (`App/LinkCommands.swift`).
Jede App und jede Webseite kann solche Links öffnen. Was sofort aufnimmt — `fullscreen`, `last`, `record` (nur Start) —
fragt deshalb **immer** erst nach: Fenster „Aufnahme per Link?“ (`LinkConfirmWindowController`, schwebend, Stil wie der
Zustimmungsdialog) nennt Absender und Aktion. Den Absender liest `LinkSender` aus dem Apple Event
(`keySenderAuditTokenAttr` → `SecCode` → äußerstes App-Bundle, sonst „Das Programm …“ bzw. „Eine andere App oder
Webseite“); der Name ist fälschbar und nur Information. „Aufnehmen“ (⏎) wirkt erst nach 0,6 s Schutzzeit, die bei jedem
Zeigen neu beginnt; „Abbrechen“/Esc/Schließen verwirft. Höchstens eine Rückfrage zur Zeit; weitere Links verfallen
solange, ohne das Fenster erneut nach vorn zu holen. Abschalten lässt sich die Rückfrage bewusst nicht: Eine Einstellung
läge in den UserDefaults, die jedes Programm umschreiben kann (bis 20.10.2026 `linkCaptureWithoutConfirm` — wird beim
Start gelöscht); ein Schlüsselbund-Eintrag ließe sich von fremden Programmen genauso vorab anlegen.
Per Link geöffnete Overlays (`area`, `window`, `text`, `scroll`, auch `last`/`record` nach der Rückfrage) nehmen ⏎ und
Klicks erst nach derselben Schutzzeit an (`SelectionOverlay.armed`). Per Link ausgelöste Aufnahmen (`CaptureSource.link`)
kommen nie von selbst in die Zwischenablage — kopieren geht über Karte oder Editor; per Link erfasster Text erst nach der
Rückfrage „Text kopieren?“ mit Vorschau. Direkt laufen: Stoppen einer Aufnahme und alles, was nur Oberfläche öffnet
(Overlay, Anpinnen, Menü, Verlauf, Einstellungen). `knips://pin` nimmt aus der Zwischenablage nur Bilddaten und
Bilddateien, nie http(s)-Adressen. Kürzel und Menü-Panel rufen `CaptureCoordinator` direkt auf, ohne Rückfrage.
Test-Instanz: `KNIPS_TEST_DIR=<ordner> build/Knips.app/Contents/MacOS/Knips &`, Befehle dann über
`swiftc -O scripts/test-command.swift -o .build/knips-test-command && .build/knips-test-command <befehl>`
(URL-Aufrufe landen sonst bei der installierten App). Dieser Kanal gilt als intern (ohne Rückfrage);
`link:<befehl>` verhält sich wie ein Link von außen. In der Sandbox fasst Knips die Zwischenablage nie an, nutzt die
Einstellungs-Domäne `de.birkgroup.knips.sandbox` und bietet keine Übernahme der macOS-Kürzel an.
Befehle, die das Auswahl-Overlay öffnen, nicht nebenbei testen — das Overlay erscheint auf dem Bildschirm.

## Tempo (gemessen 08.10.2026, M4, zwei 4K-Bildschirme)

- Overlay erscheint sofort als nicht-aktivierendes Panel; das Standbild (~150–260 ms) wird darunter
  aufgenommen. Knips-Fenster sind per Content-Filter ausgeschlossen, die Ziel-App bleibt aktiv. Den Eintrag von Knips
  für den Filter merkt sich `ScreenCapture.ownApp`: Mit `onScreenWindowsOnly` führt ScreenCaptureKit nur Apps, deren
  Fenster schon angekommen sind — Knips fehlte dort, wenn sonst kein Knips-Fenster sichtbar war und das gerade gezeigte
  Overlay noch nicht. Der Filter schloss dann nichts aus, das Overlay landete im Standbild (Fadenkreuz doppelt, Aufnahme
  abgedunkelt mit Hinweiszeile; bis 29.11.2026, nur manchmal — je nachdem, wann das Overlay ankam). Einmal geholt aus der Liste
  aller Fenster; der Ausschluss gilt für die App, also auch für Fenster, die erst nach der Abfrage erscheinen. Dasselbe
  gilt für Videos und Scroll-Screenshots (Rahmen, Leisten).
- Nach dem Loslassen: 2 ms im Hauptthread. PNG-Kodierung, Schreiben, Vorschaubild laufen über
  `PNGPromise` im Hintergrund; die Zwischenablage liefert PNG/TIFF erst bei Anfrage.
  `CaptureStore.waitUntilWritten` vor Kopieren/Ziehen/Löschen/Öffnen.
- Texterkennung in überlappenden Kacheln je ≤ 2048 px (`TextRecognizer`, `SensitiveDetector.ocrMaxPixel`):
  4K „genau“ im Ganzen dauerte auf einem textreichen Bildschirm 35 s. Nie stärker als 0,5 verkleinert; ist
  die Schrift dann zu klein (1×-Bildschirme), zweiter Durchgang in voller Größe. Früher wurde das ganze Bild
  auf 2048 px verkleinert: 1400×14080 fand 0 von 16 E-Mails, 4K in 1× 2 von 9. Gemessen 20.10.2026
  (`--selftest ocr-bench`): 4K Retina textreich 0,17 s (vorher 0,18 s), 5K Retina textreich 0,45 s,
  1400×14080 0,27 s mit 16/16, 4K 1× 0,5–1,25 s, 4K ohne Text 0,26 s. Wörter gehören der Kachel, die
  für ihre Mitte zuständig ist; über Nähte geteilte Zeilen werden verbunden. Video: Frames sind ≤ 2048 px,
  zusätzlich unveränderte Frames überspringen (`FrameSignature`).
- `--selftest perf` misst das alles (Bildschirmfoto nur im Speicher, gibt nur Zeiten aus).

## Oberfläche

Menü-Panel (`UI/MenuPanel.swift`): dunkles Panel mit Raster.

**Lage der Fenster** (`UI/WindowPlacement.swift`): Neue Fenster erscheinen auf dem Bildschirm mit der Maus, mittig wie bei macOS, und
werden nie größer als der Platz zwischen Menüleiste und Dock (`NSWindow.place`). `NSWindow.center()` nimmt immer den ersten
Bildschirm und lässt zu hohe Fenster unten hinausragen: Auf einem MacBook mit „Größerer Text“ (1024 × 640 Punkte) lag so das
untere Fünftel der Einstellungen hinter dem Dock und unter dem Bildschirmrand. Einstellungen und Verlauf merken sich ihre Lage und
rücken vor dem Zeigen nur herein, wenn der Bildschirm inzwischen kleiner ist (`fitToScreen`). SwiftUI-Inhalt kommt über `setContent` ins Fenster: Ein `NSHostingView` direkt
als `contentView` ersetzt bei jedem Layout die Mindestgröße des Fensters durch seine eigene. Ist die Seitenleiste der
Einstellungen zu hoch, rückt sie erst enger zusammen und scrollt dann. In den Leisten der Editoren behalten die Knöpfe ihre Breite
(`fixedSize`); wird es eng, greift die nächste, kürzere Fassung der Leiste.

Markensprache der App-Familie: `docs/design.md`, Werte nur aus `UI/Brand.swift`, Zeichen und
Wortmarke `UI/BrandMark.swift`. Bausteine für die Fenster in `UI/Controls.swift`: `BrandToggle` (Schalter Königsblau),
`BrandSegmented`, `BrandSelect` (Auswahlfeld, Menü unter dem Feld), `BrandButtonStyle` (.primary/.secondary/.quiet),
`BrandKeycap`/`BrandKeys` (Tastenkappen, Sondertasten als SF Symbol), `KeyCombo.inlineText` (Kürzel im Fließtext),
`BrandCard`/`BrandSection`/`BrandRow`/`BrandRowDivider`, `BrandStatusIcon` (erledigt/fehlt/freiwillig),
`BrandStatusDot`, `BrandIconTile`, `BrandOverline`, `BrandLink`, `BrandDialogWindow`/`BrandDialog`/`BrandDialogPoint`.
Das alte `Theme` und `PillButtonStyle` liegen unverändert in `UI/LegacyTheme.swift`, nur für noch nicht umgestellte Ansichten.

Einstellungen (`App/SettingsWindow.swift`): dunkle Seitenleiste über die volle Höhe (Zeichen + Wortmarke, Gruppen
START · AUFNAHME · BEARBEITEN · APP, gewählter Eintrag gehoben mit Pfeil, unten „Bereit“ bzw. „N Schritte offen“ und
die Version in Mono), rechts Papier mit Seitentitel, Abschnitten und weißen Karten. Erste Seite **Start** („So geht's“):
Kürzel als Tastenkappen, drei Schritte, Bereit-Check (`App/Readiness.swift`): Bildschirmaufnahme-Freigabe, Mikrofon
(freiwillig, zählt nur bei „Mikrofon aufnehmen“), Kürzel registriert und nicht von macOS belegt, Ablageordner erreichbar.
Geprüft beim Öffnen, sobald das Fenster aktiv wird, und alle 2 s auf Start und Datenschutz. Öffnen ohne Bereich zeigt Start,
solange etwas fehlt. **Darstellung** (Allgemein): `appearance` = system/light/dark → `NSApp.appearance` beim Start und
sofort bei Änderung; die Fenster setzen keine eigene Darstellung. Seitenleiste, Menü-Panel und Pillen bleiben dunkel.
**In Bildschirmübertragungen verbergen** (Datenschutz, `hideFromScreenSharing`, Standard aus): `ScreenSharing` in
`Support/Settings.swift` setzt `sharingType = .none` für alle Knips-Fenster — beim Anlegen (`ScreenSharing.apply(to:)`
an jeder Fenster-Fabrik), beim Umschalten für alle offenen, und als Auffangnetz beim Erscheinen/Aktivieren
(`ScreenSharing.start`). Aus: `.readOnly`, andere Apps (Teams, Zoom, Discord) sehen Knips wie jedes Fenster. Knips' eigene
Standbilder und Videos lassen Knips-Fenster immer weg (Content-Filter). Selbsttest `settings`: ScreenCaptureKit liefert
ein Knips-Fenster mit der Einstellung leer (gemessen 21.10.2026).

Verlauf (`UI/HistoryWindow.swift`): Kopf mit Titel und Anzahl, Filter als Segment-Schalter, Karten mit Meta in Mono,
Maus darüber: Königsblau-Linie und kleine dunkle Knöpfe. Dialoge (Zustimmung, „Aufnahme per Link?“, „Text kopieren?“,
Freigabe, „Kürzel für Knips übernehmen?“) sind `BrandDialogWindow`: randlose Karte mit Radius 22,
Esc und ⌘W schließen. Die Link-Rückfrage zeigt ihre Schutzzeit (Primärknopf blass,
Fortschritt darunter). Die Kürzel-Übernahme ist modal (`NSApp.runModal`) wie früher der NSAlert, ⏎ = Übernehmen.

## Nicht automatisch prüfbar

Am Gerät testen: Maus-Hover auf den Karten (Klicks prüft `cards`), Ziehen aus den Karten in andere Apps,
das interaktive Auswahl-Overlay, Mikrofon-Aufnahme, Ton aus einem echten Videocall (Browser, Discord). Außerdem: Bildschirm ab-/anstecken (Karten ziehen um,
Overlay bricht ab, Scroll-Leiste beendet mit Speichern), volle Platte während einer echten Aufnahme
(endet vorher von selbst, mit Meldung), Beenden über das Menü während einer echten Aufnahme, Auflösung umstellen, während
ein Video läuft.
Editoren: Hover auf Werkzeugen und Knöpfen, Fenster ziehen an freier Stelle der oberen Leiste, Vollbild (die leere
`NSToolbar`, die die Ampel-Knöpfe mittig neben die Leiste setzt, wird dort ausgeblendet).
Updates: „Neu starten und aktualisieren“ mit echtem Neustart (der Ende-zu-Ende-Test installiert beim Beenden, ein
Neustart öffnete die Testkopie sichtbar), und ein echtes Update über GitHub nach dem ersten Release mit Updater.
