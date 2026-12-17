// Translations: i18n.json holds {"langs": [...], "strings": {key: [es, en, pt]}},
// generated from src/i18n.py. t() follows i18n.t of the Python build:
// unknown keys return the fallback (or the key), and {placeholders} are
// filled only when parameters are given; a formatting error returns the
// text unformatted.
(function (global) {
  "use strict";

  let langs = ["ES", "EN", "PT"];
  let strings = {};
  let current = 0;

  // {name}, {name:.2f}, {name:+.2f}, plus the {{ and }} escapes of str.format.
  const FIELD = /\{\{|\}\}|\{(\w+)(?::(\+)?\.(\d+)f)?\}/g;

  /**
   * number.toFixed(digits) with Python's rounding: an exact tie keeps the
   * even digit (f"{1.125:.2f}" is "1.12", toFixed gives "1.13") and -0.0
   * keeps its sign.
   */
  function fixed(number, digits) {
    const out = number.toFixed(digits);
    if (!Number.isFinite(number) || Math.abs(number) >= 1e21) return out;
    const extra = 30;
    const exact = number.toFixed(digits + extra);
    const tail = exact.slice(-extra);
    let result = out;
    if (/^50*$/.test(tail)) {
      const truncated = exact.slice(0, -extra).replace(/\.$/, "");
      if (Number(truncated[truncated.length - 1]) % 2 === 0) result = truncated;
    }
    return Object.is(number, -0) || (number < 0 && !result.startsWith("-")) ? "-" + result : result;
  }

  function format(text, params) {
    let failed = false;
    const out = text.replace(FIELD, (whole, name, plus, digits) => {
      if (whole === "{{") return "{";
      if (whole === "}}") return "}";
      if (!(name in params)) {
        failed = true;
        return whole;
      }
      const value = params[name];
      if (digits === undefined) return String(value);
      const number = Number(value);
      if (!Number.isFinite(number)) {
        failed = true;
        return whole;
      }
      const text = fixed(number, Number(digits));
      return plus && !text.startsWith("-") ? "+" + text : text;
    });
    return failed ? text : out;
  }

  function t(key, params, fallback) {
    const entry = strings[key];
    const text = entry ? entry[current] : (fallback !== undefined ? fallback : key);
    return params ? format(text, params) : text;
  }

  async function load(lang) {
    const response = await fetch("i18n.json");
    const data = await response.json();
    langs = data.langs;
    strings = data.strings;
    setLanguage(lang);
  }

  function setLanguage(lang) {
    const index = langs.indexOf(lang);
    if (index >= 0) current = index;
    document.documentElement.lang = langs[current].toLowerCase();
  }

  function language() {
    return langs[current];
  }

  // Fill every [data-i18n] (text) and [data-i18n-tip] (tooltip) under root.
  function apply(root) {
    (root || document).querySelectorAll("[data-i18n]").forEach((node) => {
      node.textContent = (node.dataset.prefix || "") + t(node.dataset.i18n);
    });
    (root || document).querySelectorAll("[data-i18n-tip]").forEach((node) => {
      node.dataset.tip = t(node.dataset.i18nTip);
    });
  }

  global.I18n = { t, load, setLanguage, language, apply, format, fixed, languages: () => langs.slice() };
})(window);
