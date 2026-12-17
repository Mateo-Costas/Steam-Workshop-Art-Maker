// Number formatting of the web pages against Python's str.format.
// Run: node --test desktop/tests/*.test.mjs
// The cases come from tools/dump_format_cases.py (Python's own output).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const here = (name) => fileURLToPath(new URL(name, import.meta.url));

/** I18n as the pages see it: i18n.js run in a sandbox with a bare `window`. */
function loadI18n() {
  const sandbox = { window: {} };
  vm.runInNewContext(readFileSync(here("../web/js/i18n.js"), "utf8"), sandbox);
  return sandbox.window.I18n;
}

const I18n = loadI18n();
const cases = JSON.parse(readFileSync(here("format_cases.json"), "utf8"));

test("fixed() prints what Python's {:.Nf} prints", () => {
  const wrong = cases
    .map((c) => ({ ...c, got: I18n.fixed(Number(c.value), c.digits) }))
    .filter((c) => c.got !== c.plain);
  assert.deepEqual(wrong.slice(0, 10), []);
});

test("format() prints what Python's {name:+.Nf} prints", () => {
  const wrong = cases
    .map((c) => ({ ...c, got: I18n.format(`{x:+.${c.digits}f}`, { x: Number(c.value) }) }))
    .filter((c) => c.got !== c.signed);
  assert.deepEqual(wrong.slice(0, 10), []);
});

test("ties round to the even digit, unlike toFixed", () => {
  assert.equal((1.125).toFixed(2), "1.13");
  assert.equal(I18n.fixed(1.125, 2), "1.12");
  assert.equal(I18n.fixed(2.5, 0), "2");
  assert.equal(I18n.fixed(3.5, 0), "4");
  assert.equal(I18n.fixed(-0.5, 0), "-0");
  assert.equal(I18n.fixed(-0, 1), "-0.0");
});

test("format() follows str.format for fields, escapes and missing values", () => {
  assert.equal(I18n.format("{n} archivos, {mb:.2f} MB", { n: 3, mb: 1.125 }), "3 archivos, 1.12 MB");
  assert.equal(I18n.format("{{literal}} {a}", { a: "x" }), "{literal} x");
  // A missing parameter: Python's t() returns the text unformatted.
  assert.equal(I18n.format("{a} y {b}", { a: 1 }), "{a} y {b}");
  assert.equal(I18n.format("{v:.1f}", { v: "abc" }), "{v:.1f}");
});
