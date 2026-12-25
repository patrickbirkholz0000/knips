// Prüft im Browser (Attrappe), dass nichts unzensiert hinausgeht: Kopieren, Fertig, Text kopieren und Speichern
// warten auf die laufende Zensur; Klicks auf Text und gezogene Balken wirken auch, bevor der Text erkannt ist;
// Widerrufen ohne leere Schritte; gescheiterte Texterkennung wird gemeldet. Bildschirmfotos nach <ausgabeordner>.
// Aufruf: pnpm dev, dann node scripts/editor-safety.mjs [ausgabeordner=shots/editor-safety]
import { chromium } from "playwright";
import { existsSync, readdirSync, mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const out = process.argv[2] ?? "shots/editor-safety";
mkdirSync(out, { recursive: true });
function findChromium() {
  const cache = join(homedir(), "Library/Caches/ms-playwright");
  if (!existsSync(cache)) return undefined;
  for (const d of readdirSync(cache).filter((d) => d.startsWith("chromium-")).sort().reverse()) {
    for (const p of [join(cache, d, "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"), join(cache, d, "chrome-mac/Chromium.app/Contents/MacOS/Chromium")])
      if (existsSync(p)) return p;
  }
}
let browser;
try { browser = await chromium.launch(); } catch { browser = await chromium.launch({ executablePath: findChromium() }); }
const port = process.env.KNIPS_SHOT_PORT ?? "1430";
const failed = [];
const check = (name, ok, extra = "") => {
  console.log(`   ${ok ? "ok    " : "FALSCH"} ${name}${extra ? ` — ${extra}` : ""}`);
  if (!ok) failed.push(name);
};

async function open(query = "", dark = false) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 640 }, deviceScaleFactor: 2, colorScheme: dark ? "dark" : "light" });
  page.on("pageerror", (e) => check("keine Fehler in der Seite", false, e.message));
  await page.goto(`http://localhost:${port}/#/editor/00000000-0000-4000-8000-000000000001${query}`);
  await page.waitForSelector(".ed-stage canvas");
  await page.waitForTimeout(700);
  const b = await page.locator(".ed-stage").boundingBox();
  const s = Math.min((b.width - 64) / 1400, (b.height - 64) / 880, 0.5);
  const ox = b.x + Math.round((b.width - 1400 * s) / 2), oy = b.y + Math.round((b.height - 880 * s) / 2);
  return {
    page,
    pt: (x, y) => [ox + x * s, oy + y * s],
    pill: () => page.locator(".ed-pill").innerText({ timeout: 300 }).catch(() => ""),
    commits: () => page.evaluate(() => (window.__commits ?? []).map((c) => c.action)),
    release: () => page.evaluate(() => window.__releaseText()),
    enabled: (title) => page.locator(`button[title^="${title}"]`).isEnabled(),
    shot: (n) => page.screenshot({ path: `${out}/${n}.png` }),
    drag: async (from, to) => {
      await page.mouse.move(...from);
      await page.mouse.down();
      await page.mouse.move(...to, { steps: 5 });
      await page.mouse.up();
    },
    /** Ist der Bildpunkt (Pixel des Originals) schwarz übermalt? Gelesen von der Zeichenfläche. */
    black: async (x, y) => {
      const [px, py] = [ox + x * s, oy + y * s];
      const shot = await page.screenshot({ clip: { x: Math.round(px) - 1, y: Math.round(py) - 1, width: 2, height: 2 } });
      return page.evaluate(async (b64) => {
        const img = new Image();
        img.src = `data:image/png;base64,${b64}`;
        await img.decode();
        const c = document.createElement("canvas");
        c.width = img.width; c.height = img.height;
        const g = c.getContext("2d");
        g.drawImage(img, 0, 0);
        const d = g.getImageData(0, 0, c.width, c.height).data;
        let max = 0;
        for (let i = 0; i < d.length; i += 4) max = Math.max(max, d[i], d[i + 1], d[i + 2]);
        return max < 60;
      }, shot.toString("base64"));
    },
  };
}
const MAIL = [640, 262];
const IBAN = [560, 374];

async function waits() {
  console.log("Aktionen warten auf die laufende Zensur:");
  const e = await open("?text=langsam");
  await e.page.keyboard.press("x");
  await e.page.mouse.click(...e.pt(...MAIL)); // Klick auf Text, der noch nicht erkannt ist
  await e.page.waitForTimeout(150);
  await e.page.keyboard.press("Control+c");
  await e.page.waitForTimeout(400);
  const pill = await e.pill();
  check("Kopieren wartet und sagt es", (await e.commits()).length === 0 && pill.includes("wird danach kopiert"), pill);
  await e.shot("1-wartet");
  await e.page.keyboard.press("Control+c"); // noch einmal: zählt nicht doppelt
  await e.page.keyboard.press("Control+Enter");
  await e.page.waitForTimeout(200);
  check("Fertig wartet ebenso", (await e.commits()).length === 0 && (await e.pill()).includes("geschlossen"), await e.pill());
  await e.release();
  await e.page.waitForTimeout(900);
  const commits = await e.commits();
  check("danach beide, je einmal", JSON.stringify(commits) === '["copy","done"]' || JSON.stringify(commits) === '["copy"]', JSON.stringify(commits));
  check("die angeklickte Zeile ist verdeckt", await e.black(...MAIL));
  await e.shot("2-danach");
  await e.page.close();
}

async function auto() {
  console.log("Auto-Zensur läuft noch, während kopiert und fertig gemeldet wird:");
  const e = await open("?text=langsam&auto=1");
  await e.page.click('button[title^="Findet E-Mails"]');
  await e.page.keyboard.press("Control+Enter");
  await e.page.waitForTimeout(300);
  const pill = await e.pill();
  check("Fertig wartet auf die Auto-Zensur", (await e.commits()).length === 0 && pill.includes("wird danach gespeichert und geschlossen"), pill);
  await e.shot("6-auto-wartet");
  await e.release();
  await e.page.waitForTimeout(900);
  check("danach gespeichert, E-Mail und IBAN verdeckt", (await e.commits()).join() === "done" && (await e.black(...MAIL)) && (await e.black(...IBAN)), (await e.commits()).join());
  await e.page.close();
}

async function late() {
  console.log("Balken, bevor der Text erkannt ist:");
  const e = await open("?text=langsam");
  await e.page.keyboard.press("x");
  await e.drag(e.pt(560, 366), e.pt(700, 372));
  await e.page.waitForTimeout(150);
  await e.shot("3-balken-vorher");
  await e.release();
  await e.page.waitForTimeout(500);
  await e.shot("4-balken-nachher");
  check("gezogener Balken passt sich an die Wörter an", await e.black(...IBAN));
  await e.page.keyboard.press("Control+z");
  await e.page.waitForTimeout(150);
  check("ein Widerrufen nimmt ihn ganz zurück", !(await e.black(...IBAN)) && !(await e.enabled("Widerrufen")));
  await e.page.close();
}

async function undo() {
  console.log("Widerrufen und Wiederholen:");
  const e = await open();
  await e.page.keyboard.press("r");
  await e.drag(e.pt(380, 490), e.pt(1300, 580));
  await e.page.waitForTimeout(100);
  await e.page.keyboard.press("Control+z");
  await e.page.waitForTimeout(100);
  check("nach dem Widerrufen geht Wiederholen", await e.enabled("Wiederholen"));
  await e.page.keyboard.press("v");
  await e.page.mouse.click(...e.pt(1200, 800)); // verirrter Klick ins Leere
  await e.page.waitForTimeout(100);
  check("ein Klick ins Leere lässt Wiederholen stehen und legt keinen Schritt an", (await e.enabled("Wiederholen")) && !(await e.enabled("Widerrufen")));
  await e.page.keyboard.press("Control+Shift+z");
  await e.page.keyboard.press("v");
  await e.page.mouse.click(...e.pt(840, 491)); // Rechteck nur auswählen
  await e.page.waitForTimeout(100);
  await e.page.keyboard.press("Control+z");
  await e.page.waitForTimeout(100);
  check("Auswählen zählt nicht als Schritt: ein Widerrufen entfernt das Rechteck", !(await e.enabled("Widerrufen")));
  await e.page.close();
}

async function missing() {
  console.log("Texterkennung scheitert:");
  const e = await open("?text=fehlt&auto=1", true);
  await e.page.keyboard.press("x");
  await e.page.mouse.click(...e.pt(...MAIL));
  await e.page.waitForTimeout(400);
  const pill = await e.pill();
  check("Klick auf Text sagt, dass er nicht lesbar ist", pill.includes("nicht lesbar"), pill);
  await e.shot("5-nicht-lesbar");
  await e.page.click('button[title^="Findet E-Mails"]');
  await e.page.waitForTimeout(400);
  check("Auto-Zensur gescheitert: Hinweis statt „nichts gefunden“", (await e.pill()).includes("nicht lesbar"), await e.pill());
  await e.drag(e.pt(400, 250), e.pt(900, 275)); // von Hand geht es weiter
  await e.page.waitForTimeout(200);
  check("Balken von Hand geht trotzdem", await e.black(...MAIL));
  await e.page.close();
}

await Promise.all([waits(), auto(), late(), undo(), missing()]);
await browser.close();
if (failed.length) {
  console.log(`FEHLER: ${failed.join(", ")}`);
  process.exit(1);
}
console.log("OK");
