# libimagequant 2.18.0

Farbreduktion auf höchstens 256 Farben für die Ausgabe „Automatisch“ (`Support/PalettePNG.swift`).

- Quelle: <https://github.com/ImageOptim/libimagequant>, Tag `2.18.0` (letzte Fassung in C)
- Archiv: `https://github.com/ImageOptim/libimagequant/archive/refs/tags/2.18.0.tar.gz`,
  SHA-256 `790d2593a587f9a27cec6245ee7a212b34b0aa63cac6383e550eda01236be636`
- Lizenz: GPL v3 oder später, siehe `COPYRIGHT` (liegt als `libimagequant-LICENSE.txt` auch in der App)
- Übernommen sind unverändert die Quelldateien der Bibliothek (`*.c`, `*.h`), die öffentliche Kopfdatei liegt in
  `include/`. Nicht übernommen: Beispiel, Tests, Anbindungen an andere Sprachen, Build-Dateien.

Auf Intel rechnet die Bibliothek mit SSE, auf Apple Silicon ohne. Geprüft am 25.12.2026 auf einem x64-Rechner von GitHub mit
erzeugten Bildern (Oberfläche mit Schriftkanten, Durchsicht, Rauschen wie in einem Foto, 4K-Vollbild): Mit und ohne SSE, mit gcc und
clang und mit eingeschalteten Prüfungen (`assert`) kommt Bit für Bit dasselbe heraus. Auf Apple Silicon sind Farbzahl und Abstand
zum Original dieselben.

Eine neue Fassung nur bewusst übernehmen: Dateien ersetzen, Prüfsumme hier nachtragen, `--selftest output` laufen lassen.
