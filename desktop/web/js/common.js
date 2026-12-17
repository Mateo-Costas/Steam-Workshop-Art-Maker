// Shared helpers of every window: the Tauri bridge, error text, DOM building,
// tooltips, paths and the clipboard.
(function (global) {
  "use strict";

  const tauri = global.__TAURI__;
  const t = (...args) => global.I18n.t(...args);

  /** Marker of a job stopped with Cancelar (jobs.rs CANCELLED). */
  const CANCELLED = "__cancelled__";

  function invoke(command, args) {
    return tauri.core.invoke(command, args || {});
  }

  function listen(event, handler) {
    return tauri.event.listen(event, (e) => handler(e.payload));
  }

  /** Text of a failed command: "i18n:<key>" errors are translated. */
  function errorText(error, params) {
    const text = typeof error === "string" ? error : (error && error.message) || String(error);
    return text.startsWith("i18n:") ? t(text.slice(5), params) : text;
  }

  function isCancelled(error) {
    return error === CANCELLED;
  }

  /** el("div.a.b", {attrs}, children...): a small element builder. */
  function el(spec, attrs, ...children) {
    const [tag, ...classes] = spec.split(".");
    const node = document.createElement(tag || "div");
    if (classes.length) node.className = classes.join(" ");
    if (attrs) {
      for (const [key, value] of Object.entries(attrs)) {
        if (value === undefined || value === null || value === false) continue;
        if (key === "text") node.textContent = value;
        else if (key === "style" && typeof value === "object") Object.assign(node.style, value);
        else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
        else if (key === "dataset") Object.assign(node.dataset, value);
        else if (value === true) node.setAttribute(key, "");
        else node.setAttribute(key, value);
      }
    }
    for (const child of children.flat()) {
      if (child === null || child === undefined || child === false) continue;
      node.append(child instanceof Node ? child : document.createTextNode(String(child)));
    }
    return node;
  }

  /** <label class="check"> with a checkbox; `.input` is the checkbox. */
  function checkBox(text, checked, onChange) {
    const input = el("input", { type: "checkbox" });
    input.checked = Boolean(checked);
    if (onChange) input.addEventListener("change", () => onChange(input.checked));
    const label = el("label.check", null, input, el("span", { text }));
    label.input = input;
    return label;
  }

  /** On/off switch (CTkSwitch); `color` is the "on" colour. */
  function switchBox(text, checked, onChange, color) {
    const input = el("input", { type: "checkbox", role: "switch" });
    input.checked = Boolean(checked);
    if (onChange) input.addEventListener("change", () => onChange(input.checked));
    const label = el("label.switch", null, input, el("span.track"), el("span", { text }));
    if (color) label.style.setProperty("--switch-on", color);
    label.input = input;
    return label;
  }

  /** Radio button of group `name`. */
  function radioBox(name, value, text, checked, onChange) {
    const input = el("input", { type: "radio", name, value });
    input.checked = Boolean(checked);
    if (onChange) input.addEventListener("change", () => input.checked && onChange(value));
    const label = el("label.radio", null, input, el("span", { text }));
    label.input = input;
    return label;
  }

  // ------------------------------------------------------------- tooltip
  let tipNode = null;
  let tipTimer = null;

  function hideTip() {
    clearTimeout(tipTimer);
    if (tipNode) tipNode.hidden = true;
  }

  function placeTip(x, y) {
    const pad = 8;
    let left = x + 12;
    let top = y + 12;
    const rect = tipNode.getBoundingClientRect();
    if (left + rect.width > innerWidth - pad) left = Math.max(pad, innerWidth - rect.width - pad);
    if (top + rect.height > innerHeight - pad) top = Math.max(pad, y - rect.height - 8);
    tipNode.style.left = left + "px";
    tipNode.style.top = top + "px";
  }

  /** Hover tooltips for every element with data-tip (delegated). */
  function installTooltips() {
    tipNode = el("div", { id: "tooltip", hidden: true, role: "tooltip" });
    document.body.append(tipNode);
    let target = null;
    document.addEventListener("mouseover", (e) => {
      const found = e.target.closest && e.target.closest("[data-tip]");
      if (found === target) return;
      target = found;
      hideTip();
      if (!found || !found.dataset.tip) return;
      const { clientX, clientY } = e;
      tipTimer = setTimeout(() => {
        tipNode.textContent = found.dataset.tip;
        tipNode.hidden = false;
        placeTip(clientX, clientY);
      }, 450);
    });
    document.addEventListener("mousedown", hideTip);
    document.addEventListener("keydown", hideTip);
    window.addEventListener("blur", hideTip);
  }

  // --------------------------------------------------------------- paths
  function baseName(path) {
    return String(path).split(/[\\/]/).pop();
  }

  function dirName(path) {
    const text = String(path);
    const at = Math.max(text.lastIndexOf("\\"), text.lastIndexOf("/"));
    return at > 0 ? text.slice(0, at) : text;
  }

  function extension(path) {
    const name = baseName(path);
    const dot = name.lastIndexOf(".");
    return dot > 0 ? name.slice(dot).toLowerCase() : "";
  }

  const VIDEO_EXTS = [".mp4", ".avi", ".mov", ".mkv", ".webm", ".m4v", ".flv"];
  const IMAGE_EXTS = [".jpg", ".jpeg", ".png", ".bmp", ".webp"];
  const MEDIA_EXTS = [".gif", ...VIDEO_EXTS, ...IMAGE_EXTS];

  /** asset: URL of a local file the backend allowed (allow_asset). */
  function fileUrl(path) {
    return tauri.core.convertFileSrc(String(path));
  }

  // ----------------------------------------------------------- clipboard
  async function copyText(text) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (_) {
      const area = el("textarea", { style: { position: "fixed", opacity: "0" } });
      area.value = text;
      document.body.append(area);
      area.select();
      const ok = document.execCommand("copy");
      area.remove();
      return ok;
    }
  }

  // -------------------------------------------------------------- misc
  /** Native file picker (tauri-plugin-dialog); null when cancelled. */
  function pickFiles(options) {
    return tauri.dialog.open(options);
  }

  /** Disable the browser's own shortcuts that make no sense in a desktop app. */
  function desktopBehaviour() {
    document.addEventListener("contextmenu", (e) => {
      if (!e.target.closest("input, textarea, .selectable")) e.preventDefault();
    });
    document.addEventListener("keydown", (e) => {
      const key = e.key.toLowerCase();
      if ((e.ctrlKey && ["r", "p", "f", "g", "u"].includes(key)) || key === "f5" || key === "f3") {
        e.preventDefault();
      }
    });
  }

  /** Start of a secondary window: desktop behaviour, font scale and language. */
  async function bootWindow() {
    desktopBehaviour();
    const info = await invoke("app_info");
    const ui = (info.config && info.config.ui) || {};
    const scale = Number(ui.scale || 100);
    document.documentElement.style.setProperty("--scale", String([100, 125, 150].includes(scale) ? scale / 100 : 1));
    await I18n.load(ui.language || "ES");
    return info;
  }

  function setPct(input) {
    const min = Number(input.min);
    const max = Number(input.max);
    const pct = ((Number(input.value) - min) / (max - min)) * 100;
    input.style.setProperty("--pct", pct + "%");
  }

  global.WA = {
    tauri, t, CANCELLED, invoke, listen, errorText, isCancelled, el,
    installTooltips, hideTip, baseName, dirName, extension, fileUrl, copyText, pickFiles,
    VIDEO_EXTS, IMAGE_EXTS, MEDIA_EXTS, desktopBehaviour, bootWindow, setPct, checkBox, switchBox, radioBox,
  };
})(window);
