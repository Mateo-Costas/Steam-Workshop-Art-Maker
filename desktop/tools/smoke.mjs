// Smoke check of the running app through the DevTools protocol.
//
//   1. Start a debug build with the DevTools port open, on a scratch home
//      (the check adds its own GIF to the recent files):
//        WKART_HOME=<scratch folder> WKART_DEVTOOLS_PORT=9333 target/debug/WorkshopArt.exe
//   2. node desktop/tools/smoke.mjs
//
// It writes a 1x1 GIF with one fragment and no manifest to a temporary folder
// (the step 4 list then has files but no format) and, in every language, loads
// it, visits the four steps, the help and the fragment-result dialog (with and
// without the 2-part hint). It fails when the page shows text only a bug
// produces: "null", "undefined", "NaN", "[object Object]", an unfilled
// {placeholder} or a bare translation key; script errors on the page fail it
// too, and so do step 2 without one chip (text and tooltip) per colour style
// or with sliders whose ranges are not the engine's, and a help without the
// new-version checkbox. The language setting is put back at the end. It never reads or writes
// the clipboard.
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const PORT = process.env.WKART_DEVTOOLS_PORT || "9333";
const MAIN_URL = "http://tauri.localhost/";
const GIF_1X1 = Buffer.from("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7", "base64");
const fixture = mkdtempSync(join(tmpdir(), "wkart-smoke-"));
const file = join(fixture, "smoke.gif");
writeFileSync(file, GIF_1X1);
mkdirSync(join(fixture, "smoke_workshop", "fragmentos"), { recursive: true });
writeFileSync(join(fixture, "smoke_workshop", "fragmentos", "smoke_part_1.gif"), GIF_1X1);

const keys = Object.keys(JSON.parse(readFileSync(
  fileURLToPath(new URL("../web/i18n.json", import.meta.url)), "utf8")).strings).filter((k) => k.includes("_"));

/** One DevTools session on the main window. */
async function connect() {
  const pages = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json();
  const main = pages.find((p) => p.type === "page" && p.url === MAIN_URL);
  if (!main) throw new Error(`no main window on port ${PORT}: start the debug build with WKART_DEVTOOLS_PORT=${PORT}`);
  const ws = new WebSocket(main.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let id = 0;
  const pending = new Map();
  const errors = [];
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) {
      pending.get(msg.id)(msg);
      pending.delete(msg.id);
    } else if (msg.method === "Runtime.exceptionThrown") {
      const d = msg.params.exceptionDetails;
      errors.push(`script error: ${d.exception?.description || d.text}`);
    } else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") {
      errors.push(`console.error: ${msg.params.args.map((a) => a.value ?? a.description).join(" ")}`);
    }
  };
  const send = (method, params = {}) => new Promise((resolve) => {
    pending.set(++id, resolve);
    ws.send(JSON.stringify({ id, method, params }));
  });
  /** Run `expression` in the page; resolves with its (awaited) value. */
  const run = async (expression) => {
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.error) throw new Error(JSON.stringify(r.error));
    if (r.result.exceptionDetails) {
      throw new Error(r.result.exceptionDetails.exception?.description || r.result.exceptionDetails.text);
    }
    return r.result.result.value;
  };
  await send("Runtime.enable");
  return { run, errors, close: () => ws.close() };
}

// Runs in the page: the text nodes a bug would leave behind, in the open
// dialog when there is one, else in the whole page.
const STRAY_TEXT = `(() => {
  const keys = new Set(${JSON.stringify(keys)});
  const found = [];
  const dialogs = document.querySelectorAll(".modal");
  const root = dialogs.length ? dialogs[dialogs.length - 1] : document.body;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const parent = node.parentElement;
    if (!parent || parent.closest("[hidden]") || parent.offsetParent === null && getComputedStyle(parent).position !== "fixed") continue;
    const text = node.nodeValue.trim();
    const code = parent.closest("pre, code, textarea, .mono-box");
    if (/^(null|undefined|NaN|\\[object Object\\])$/.test(text) || keys.has(text)
        || !code && (/\\b(undefined|NaN)\\b|\\[object Object\\]/.test(text) || /\\{[a-z_]+\\}/.test(text))) {
      found.push(text.slice(0, 80));
    }
  }
  return found;
})()`;

// Runs in the page: what is wrong with the colour styles and sliders of step 2.
const STEP2_PROBLEMS = `(() => {
  const keys = new Set(${JSON.stringify(keys)});
  const found = [];
  const { styles, ranges } = App.info.colors;
  const chips = [...document.querySelectorAll("#step-2 .style-chips button")];
  if (chips.length !== styles.length) found.push(chips.length + " style chips for " + styles.length + " styles");
  for (const chip of chips) {
    const text = chip.textContent.trim(), tip = chip.dataset.tip || "";
    if (!text || keys.has(text) || !tip || keys.has(tip)) found.push("style chip " + JSON.stringify([text, tip]));
  }
  const inputs = [...document.querySelectorAll("#step-2 .slider-row input[type=range]")];
  const got = inputs.map((i) => [Number(i.min), Number(i.max)]);
  const want = ranges.map(([, min, max]) => [min, max]);
  if (JSON.stringify(got) !== JSON.stringify(want)) found.push("slider ranges " + JSON.stringify(got) + " != " + JSON.stringify(want));
  return found;
})()`;

const pause = (ms) => `new Promise((r) => setTimeout(r, ${ms}))`;

const page = await connect();
const failures = [];
const check = async (where) => {
  for (const text of await page.run(STRAY_TEXT)) failures.push(`${where}: ${JSON.stringify(text)}`);
  for (const error of page.errors.splice(0)) failures.push(`${where}: ${error}`);
};
const closeDialogs = () => page.run(`(async () => {
  while (Dialogs.isOpen()) {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await ${pause(150)};
  }
})()`);

const original = await page.run("I18n.language()");
try {
  await closeDialogs();
  const languages = await page.run("I18n.languages()");
  for (const lang of languages) {
    await page.run(`(async () => {
      [...document.querySelectorAll("#lang-switch button")].find((b) => b.textContent === ${JSON.stringify(lang)})?.click();
      await ${pause(500)};
      await App.loadFile(${JSON.stringify(file)});
      await ${pause(500)};
    })()`);
    for (let step = 0; step < 4; step++) {
      await page.run(`(async () => { App.selectStep(${step}); await ${pause(400)}; })()`);
      await check(`${lang} step ${step + 1}`);
      if (step === 1) {
        for (const problem of await page.run(STEP2_PROBLEMS)) failures.push(`${lang} step 2: ${problem}`);
      }
    }
    await page.run(`(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "F1" })); await ${pause(400)}; })()`);
    await check(`${lang} help`);
    if (!await page.run(`[...document.querySelectorAll(".modal")].pop()?.querySelector("input[type=checkbox]") != null`)) {
      failures.push(`${lang} help: no new-version checkbox`);
    }
    await closeDialogs();
    for (const preset of ["workshop_5part", "artwork_2part"]) {
      await page.run(`(() => { App.showFragmentResult({ source: ${JSON.stringify(file)}, preset: "${preset}", fragments: [] }); })()`);
      await page.run(pause(600));
      await check(`${lang} fragment result (${preset})`);
      await closeDialogs();
    }
  }
} finally {
  await page.run(`(async () => {
    [...document.querySelectorAll("#lang-switch button")].find((b) => b.textContent === ${JSON.stringify(original)})?.click();
    App.selectStep(0);
    await ${pause(300)};
  })()`).catch(() => {});
  page.close();
  rmSync(fixture, { recursive: true, force: true });
}

if (failures.length) {
  console.error(`smoke: ${failures.length} problem(s)`);
  for (const f of failures) console.error("  " + f);
  process.exit(1);
}
console.log("smoke: OK");
