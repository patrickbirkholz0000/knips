// Setzt die Version in package.json, src-tauri/tauri.conf.json und Cargo.toml ([workspace.package]).
// Der Release-Build macht das im Arbeitsverzeichnis der CI, eingecheckt wird es mit jeder neuen Version.
//   node scripts/set-version.mjs 1.2.0      (aus windows/)
import fs from "node:fs";

const version = process.argv[2] ?? "";
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  console.error(`Version '${version}' hat nicht die Form X.Y.Z.`);
  process.exit(1);
}

for (const file of ["package.json", "src-tauri/tauri.conf.json"]) {
  // Nur diese Zeile, der Rest der Datei bleibt, wie er ist.
  const text = fs.readFileSync(file, "utf8").replace(/^ {2}"version": "[^"]*"/m, `  "version": "${version}"`);
  if (JSON.parse(text).version !== version) {
    console.error(`${file}: version nicht gefunden`);
    process.exit(1);
  }
  fs.writeFileSync(file, text);
}

const cargo = fs.readFileSync("Cargo.toml", "utf8");
const re = /(\[workspace\.package\][^[]*?\nversion\s*=\s*")[^"]*(")/;
if (!re.test(cargo)) {
  console.error("Cargo.toml: version in [workspace.package] nicht gefunden");
  process.exit(1);
}
fs.writeFileSync("Cargo.toml", cargo.replace(re, (_, head, tail) => head + version + tail));
console.log(`Version ${version} gesetzt (package.json, tauri.conf.json, Cargo.toml).`);
