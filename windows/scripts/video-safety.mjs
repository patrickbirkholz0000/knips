// Prüft im Browser (Attrappe) den Video-Editor: Kopieren und Fertig warten auf die Auto-Zensur und gehen bei Fehler
// oder Abbruch nicht weiter, gespeichert wird der Stand beim Klick, Widerrufen ohne leere Schritte, Rückfrage beim
// Schließen. Aufruf: pnpm dev, dann node scripts/video-safety.mjs [ausgabeordner=shots/video-safety]
import { chromium } from "playwright";
import { existsSync, readdirSync, mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const out = process.argv[2] ?? "shots/video-safety";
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

async function open(query = "?auto=1", dark = false) {
  const page = await browser.newPage({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, colorScheme: dark ? "dark" : "light" });
  page.on("pageerror", (e) => check("keine Fehler in der Seite", false, e.message));
  await page.goto(`http://localhost:${port}/#/video/00000000-0000-4000-8000-000000000002${query}`);
  await page.waitForSelector(".vid-stage canvas");
  await page.waitForTimeout(700);
  const b = await page.locator(".vid-stage").boundingBox();
  return {
    page,
    pill: () => page.locator(".vid-pill").innerText({ timeout: 300 }).then((t) => t.replace(/\s+/g, " ")).catch(() => ""),
    calls: () => page.evaluate(() => window.__calls.map((c) => c.call + (c.document ? `(${c.document.redactions.length})` : "")).join(" ")),
    closed: () => page.evaluate(() => window.__closed === true),
    dirty: () => page.evaluate(() => window.__video.dirty),
    count: () => page.evaluate(() => window.__video.s.redactions.length),
    idle: () => page.evaluate(() => window.__video.waitUntilIdle()),
    button: (name) => page.getByRole("button", { name, exact: true }),
    shot: (n) => page.screenshot({ path: `${out}/${n}.png` }),
    drag: async (from, to) => {
      await page.mouse.move(b.x + b.width * from[0], b.y + b.height * from[1]);
      await page.mouse.down();
      await page.mouse.move(b.x + b.width * to[0], b.y + b.height * to[1], { steps: 5 });
      await page.mouse.up();
    },
    click: async (at) => page.mouse.click(b.x + b.width * at[0], b.y + b.height * at[1]),
  };
}

async function waits() {
  const e = await open();
  await e.page.click(".vid-auto");
  await e.page.waitForTimeout(150);
  await e.button("Kopieren").click();
  await e.page.waitForTimeout(150);
  const pill = await e.pill();
  check("Kopieren wartet auf die Auto-Zensur und sagt es", (await e.calls()) === "" && pill.includes("wird danach kopiert"), pill);
  await e.shot("1-wartet");
  await e.page.waitForTimeout(2200);
  check("danach: gefunden, gespeichert mit Zensur, kopiert", (await e.calls()) === "detect save(1) copy", await e.calls());
  await e.page.close();
}

async function cancelled() {
  const e = await open();
  await e.page.click(".vid-auto");
  await e.page.waitForTimeout(150);
  await e.page.keyboard.press("Control+Enter");
  await e.page.waitForTimeout(150);
  const note = await e.pill();
  await e.button("Abbrechen").click();
  await e.page.waitForTimeout(900);
  check("Abbrechen verwirft auch das wartende Fertig", note.includes("gespeichert und geschlossen") && (await e.calls()) === "" && !(await e.closed()), await e.pill());
  await e.page.close();
}

async function broken() {
  const e = await open("?auto=1&fail=detect", true);
  await e.page.click(".vid-auto");
  await e.page.waitForTimeout(150);
  await e.page.keyboard.press("Control+Enter");
  await e.page.waitForTimeout(1500);
  const pill = await e.pill();
  check("Texterkennung gescheitert: nicht gespeichert, nicht geschlossen, Hinweis", (await e.calls()) === "" && !(await e.closed()) && pill.includes("Texterkennung nicht verfügbar"), pill);
  await e.shot("2-gescheitert");
  await e.page.close();
}

async function frozen() {
  const e = await open();
  await e.drag([0.3, 0.3], [0.5, 0.4]);
  await e.page.keyboard.press("Control+s");
  await e.page.waitForTimeout(150);
  await e.drag([0.55, 0.6], [0.7, 0.7]); // während des Speicherns weiter zensiert
  await e.idle();
  await e.page.waitForTimeout(100);
  check("gespeichert wird der Stand beim Klick, Späteres bleibt ungespeichert", (await e.calls()) === "save(1)" && (await e.count()) === 2 && (await e.dirty()), await e.calls());
  await e.page.keyboard.press("Control+s");
  await e.idle();
  check("danach ist alles gespeichert", (await e.calls()) === "save(1) save(2)" && !(await e.dirty()), await e.calls());
  await e.page.close();
}

async function undo() {
  const e = await open();
  await e.drag([0.3, 0.3], [0.5, 0.4]);
  check("Zensur gezogen: ungespeichert", (await e.count()) === 1 && (await e.dirty()));
  await e.click([0.3, 0.3]); // Griff nur anklicken
  await e.button("Balken").click(); // derselbe Stil noch einmal
  await e.page.keyboard.press("Control+z");
  await e.page.waitForTimeout(100);
  check("ein Widerrufen nimmt die Zensur zurück, nichts mehr zu speichern", (await e.count()) === 0 && !(await e.dirty()));
  await e.page.close();
}

async function ask() {
  const e = await open("?ask=1");
  await e.page.waitForTimeout(100);
  await e.shot("3-rueckfrage");
  const focused = await e.page.evaluate(() => document.activeElement?.textContent);
  await e.page.keyboard.press("Escape");
  await e.page.waitForTimeout(100);
  check("Rückfrage: ⏎ liegt auf Speichern, Esc bricht ab", focused === "Speichern" && (await e.page.locator(".vid-modal").count()) === 0 && !(await e.closed()), focused);
  await e.page.close();
}

await Promise.all([waits(), cancelled(), broken(), frozen(), undo(), ask()]);
await browser.close();
if (failed.length) {
  console.log(`FEHLER: ${failed.join(", ")}`);
  process.exit(1);
}
console.log("OK");
