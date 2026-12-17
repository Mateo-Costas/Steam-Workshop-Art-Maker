// Main window: start-up splash, header, step navigation, process log, status
// bar, the current file and the job runner (src/ui/app.py and
// ui/logic/system.py of the Python build). Each step registers itself in
// App.steps from its own script.
(function () {
  "use strict";

  const { invoke, listen, el, t, errorText, isCancelled, extension, MEDIA_EXTS } = WA;
  const $ = (id) => document.getElementById(id);

  /** Below this width the two columns of step 2 stack (app.py _COMPACT_WIDTH). */
  const COMPACT_WIDTH = 1050;
  const LOG_LIMIT = 3000;

  const App = (window.App = {
    info: null,
    file: null,
    system: null,
    steps: [],
    current: 0,
    jobIcon: null,
  });

  // -------------------------------------------------------------- config
  /** Setting `a.b.c` of the configuration (as loaded at start, kept in step with configSet). */
  App.configGet = function (keyPath, fallback) {
    let value = App.config;
    for (const key of keyPath.split(".")) {
      if (value === null || typeof value !== "object" || !(key in value)) return fallback;
      value = value[key];
    }
    return value === null || value === undefined ? fallback : value;
  };

  /** Change a setting: saved at once by the backend, mirrored here. */
  App.configSet = function (keyPath, value) {
    const keys = keyPath.split(".");
    let node = App.config;
    keys.slice(0, -1).forEach((key) => {
      if (node[key] === null || typeof node[key] !== "object") node[key] = {};
      node = node[key];
    });
    node[keys[keys.length - 1]] = value;
    return invoke("set_config", { key: keyPath, value });
  };

  // ------------------------------------------------------------ status bar
  /** update_status: text, progress 0-100 (null keeps the bar) and icon. */
  App.setStatus = function (text, pct, icon) {
    $("status-text").textContent = text;
    $("status-icon").textContent = icon === undefined ? "⏳" : icon;
    if (pct !== null && pct !== undefined) {
      $("status-progress").firstElementChild.style.width = Math.max(0, Math.min(100, pct)) + "%";
    }
  };

  function setIndicator(id, prefix, value, state) {
    const node = $(id);
    node.textContent = `${prefix}: ${value}`;
    node.className = "caption " + ({ success: "c-success", warning: "c-warning", error: "c-danger" }[state] || "muted");
  }

  // ------------------------------------------------------------------ log
  let logLines = 0;
  let lastSeq = -1;

  function appendLog(line) {
    if (line.seq <= lastSeq) return;
    lastSeq = line.seq;
    const box = $("log-box");
    const stick = box.scrollTop + box.clientHeight >= box.scrollHeight - 4;
    box.append(line.text + "\n");
    if (++logLines > LOG_LIMIT) {
      box.removeChild(box.firstChild);
      logLines--;
    }
    if (stick) box.scrollTop = box.scrollHeight;
  }

  /** log_message: the line comes back through the `log` event. */
  App.log = function (level, text) {
    return invoke("log_ui", { level, text });
  };

  async function startLog() {
    const early = [];
    let live = false;
    await listen("log", (line) => (live ? appendLog(line) : early.push(line)));
    (await invoke("log_history")).forEach(appendLog);
    early.sort((a, b) => a.seq - b.seq).forEach(appendLog);
    live = true;
  }

  function paintLogToggle() {
    $("log-toggle").textContent = ($("log-box").hidden ? "▸ " : "▾ ") + t("log_title");
  }

  // ----------------------------------------------------------------- jobs
  /**
   * Run a background job (_run_cancellable): the Cancel button shows while it
   * runs; a failure is logged and shown in an error dialog titled `title`.
   * Resolves the command's answer, or undefined when it failed or was cancelled.
   */
  App.runJob = async function (title, icon, command, args) {
    App.jobIcon = icon;
    $("cancel-btn").hidden = false;
    try {
      return await invoke(command, args);
    } catch (error) {
      if (!isCancelled(error)) {
        const message = errorText(error);
        App.log("ERROR", "ERROR: " + message);
        Dialogs.error(title || t("error_title"), message);
      }
      return undefined;
    } finally {
      $("cancel-btn").hidden = true;
      App.jobIcon = null;
    }
  };

  function onJobProgress(p) {
    const text = p.key ? t(p.key) : p.text;
    App.setStatus(text, p.pct, p.icon || App.jobIcon || $("status-icon").textContent);
  }

  function cancelJob() {
    $("cancel-btn").hidden = true;
    $("status-text").textContent = t("cancelling");
    App.log("WARNING", t("cancel_requested_log"));
    invoke("cancel_job");
  }

  // ------------------------------------------------------------ the file
  /**
   * Make `path` the current file (files.py load_file + show_file_info): the
   * backend remembers it in the recents and logs it; every step refreshes.
   */
  App.loadFile = async function (path) {
    let loaded;
    try {
      loaded = await invoke("file_loaded", { path });
    } catch (error) {
      Dialogs.warn(t("not_found"), errorText(error, { path }));
      return false;
    }
    App.file = loaded;
    paintStepper();
    App.steps.forEach((step) => step.onFile && step.onFile(loaded));
    App.setStatus(t("status_file_loaded"), 100, "✅");
    return true;
  };

  /** Show the current file again (after a language change). */
  App.reloadFile = function () {
    return App.file ? App.loadFile(App.file.path) : Promise.resolve(false);
  };

  /** _require_file: warn and answer false when nothing is loaded. */
  App.requireFile = function () {
    if (App.file) return true;
    Dialogs.warn(t("warning_title"), t("select_file_first"));
    return false;
  };

  App.isVideo = () => App.file && App.file.kind === "video";
  App.isImage = () => App.file && App.file.kind === "image";

  // --------------------------------------------------------------- steps
  const stepKeys = ["step_file", "step_process", "step_fragment", "step_upload"];

  function buildStepper() {
    const nav = $("stepper");
    nav.replaceChildren(...stepKeys.map((key, index) => el("button", {
      type: "button",
      onclick: () => App.selectStep(index),
      dataset: { i18n: key, prefix: `${index + 1} · ` },
    })));
  }

  function paintStepper() {
    [...$("stepper").children].forEach((button, index) => {
      button.classList.toggle("active", index === App.current);
      button.disabled = index > 0 && !App.file;
    });
  }

  /** Stepper.select: disabled steps (no file yet) do nothing. */
  App.selectStep = function (index) {
    if (index > 0 && !App.file) return;
    App.current = index;
    document.querySelectorAll(".step").forEach((section, i) => (section.hidden = i !== index));
    paintStepper();
    const step = App.steps[index];
    if (step && step.onShow) step.onShow();
  };

  // --------------------------------------------------------- system check
  /** check_dependencies: indicators, the model list and the anime preference. */
  App.checkSystem = async function () {
    let system;
    try {
      system = await invoke("check_system");
    } catch (error) {
      App.log("ERROR", "Error comprobando dependencias: " + errorText(error));
      return;
    }
    App.system = system;
    if (system.gpu) setIndicator("ind-gpu", "GPU", system.gpu_info, "success");
    else setIndicator("ind-gpu", "GPU", t("not_detected"), "warning");
    if (system.ffmpeg) setIndicator("ind-ffmpeg", "FFmpeg", t("available"), "success");
    else setIndicator("ind-ffmpeg", "FFmpeg", t("not_found"), "error");
    if (system.models.length) setIndicator("ind-models", t("models_label"), String(system.models.length), "success");
    else setIndicator("ind-models", t("models_label"), "0", "error");
    App.steps.forEach((step) => step.onSystem && step.onSystem(system));
  };

  // ------------------------------------------------------------- header
  function buildHeader() {
    $("version").textContent = "v" + App.info.version;
    const switcher = $("lang-switch");
    switcher.replaceChildren(...I18n.languages().map((lang) => el("button", {
      type: "button",
      text: lang,
      onclick: () => changeLanguage(lang),
    })));
    paintLanguage();
    const scale = $("scale-select");
    scale.value = String(App.scale);
    if (!scale.value) scale.value = "100";
    scale.addEventListener("change", () => {
      const pct = Number(scale.value);
      App.configSet("ui.scale", pct);
      if (pct !== App.scale) Dialogs.info(t("font_scale"), t("restart_for_scale"));
    });
    $("help-btn").addEventListener("click", showHelp);
    $("update-btn").addEventListener("click", () => {
      if (updateRelease) invoke("open_url", { url: updateRelease.url }).catch(() => {});
    });
  }

  // ------------------------------------------------------ new version
  /** Newer release found by check_for_update ({ version, url }). */
  let updateRelease = null;

  /** _check_for_updates: ask the backend (at most once a day unless `force`). */
  async function checkForUpdates(force) {
    let release = null;
    try {
      release = await invoke("check_for_update", { force });
    } catch (error) {
      return; // the backend already logged why
    }
    if (release) showUpdate(release, true);
  }

  /** _show_update: the green header button and, when `announce`, a log line. */
  function showUpdate(release, announce) {
    updateRelease = release;
    const button = $("update-btn");
    button.textContent = t("update_available", { version: release.version });
    button.hidden = false;
    if (announce) App.log("INFO", t("update_log", { version: release.version, url: release.url }));
  }

  function paintLanguage() {
    [...$("lang-switch").children].forEach((b) => b.classList.toggle("active", b.textContent === I18n.language()));
  }

  /** _on_language_change: translate everything, show the file again, re-check. */
  async function changeLanguage(lang) {
    if (lang === I18n.language()) return;
    I18n.setLanguage(lang);
    await App.configSet("ui.language", lang);
    paintLanguage();
    if (updateRelease) showUpdate(updateRelease, false);
    buildSteps();
    resetIndicators();
    App.selectStep(0);
    await App.reloadFile();
    App.checkSystem();
  }

  /** Build (or rebuild, after a language change) the four steps. */
  function buildSteps() {
    App.steps.forEach((step, index) => step.build($("step-" + (index + 1))));
    I18n.apply(document);
    paintLogToggle();
  }

  function resetIndicators() {
    setIndicator("ind-gpu", "GPU", "...", "");
    setIndicator("ind-ffmpeg", "FFmpeg", "...", "");
    setIndicator("ind-models", t("models_label"), "...", "");
  }

  function showHelp() {
    if (Dialogs.isOpen()) return;
    Dialogs.modal({
      title: t("help_window_title"),
      width: 760,
      height: 680,
      build: (body) => {
        body.style.display = "flex";
        body.append(el("div.help-text.selectable", { text: t("help_text", { version: App.info.version }), tabindex: "0" }));
      },
      footStart: WA.checkBox(t("check_updates"), App.configGet("updates.check", true), (on) => {
        App.configSet("updates.check", on);
        if (on) checkForUpdates(true);
      }),
      buttons: [{ text: t("close_btn"), cls: "accent push", value: true }],
    });
  }

  // ------------------------------------------------------------- input
  function bindShortcuts() {
    document.addEventListener("keydown", (e) => {
      if (Dialogs.isOpen() || $("app").hidden) return;
      if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "o") {
        e.preventDefault();
        App.selectFile();
      } else if (e.key === "F1") {
        e.preventDefault();
        showHelp();
      } else if (e.ctrlKey && !e.altKey && ["1", "2", "3", "4"].includes(e.key)) {
        e.preventDefault();
        App.selectStep(Number(e.key) - 1);
      }
    });
  }

  /** _handle_drop: the first media file dropped is loaded in step 1. */
  function bindDrop() {
    WA.tauri.webview.getCurrentWebview().onDragDropEvent((event) => {
      const { type, paths } = event.payload;
      const zone = document.querySelector(".drop-zone");
      if (type === "enter" || type === "over") {
        if (zone) zone.classList.add("dragging");
        return;
      }
      if (zone) zone.classList.remove("dragging");
      if (type !== "drop" || $("app").hidden) return;
      const media = (paths || []).find((p) => MEDIA_EXTS.includes(extension(p)));
      if (media) {
        App.selectStep(0);
        App.loadFile(media);
      } else {
        Dialogs.warn(t("unsupported_format_title"), t("unsupported_format_msg"));
      }
    });
  }

  function bindCompactLayout() {
    const apply = () => document.body.classList.toggle("compact", innerWidth < COMPACT_WIDTH);
    window.addEventListener("resize", apply);
    apply();
  }

  // ------------------------------------------------------------- start-up
  function splashLine(msg) {
    const box = $("splash-log");
    const time = new Date().toTimeString().slice(0, 8);
    box.append(`[${time}] ${msg}\n`);
    box.scrollTop = box.scrollHeight;
  }

  /** run_splash: tools are checked (and downloaded) before the app opens. */
  async function runSplash() {
    $("splash-title").textContent = "WorkshopArt v" + App.info.version;
    let downloaded = false;
    const stop = await listen("setup-log", ({ msg, pct }) => {
      splashLine(msg);
      if (pct !== null && pct !== undefined) {
        downloaded = true;
        $("splash-status").textContent = msg;
      }
    });
    let outcome;
    try {
      outcome = await invoke("run_setup");
    } catch (error) {
      splashLine("ERROR inesperado: " + errorText(error));
      outcome = { ok: false, downloaded };
    }
    stop();
    $("splash-bar").classList.remove("indeterminate");
    if (!outcome.ok) {
      await Dialogs.error("Error de inicializacion",
        "No se pudo preparar FFmpeg, que es imprescindible.\n\nPosibles causas:\n- Sin conexion a internet\n"
        + "- Firewall o antivirus bloqueando la descarga\n- Disco lleno\n\n"
        + `Detalles en ${App.info.logs_dir}\\runtime.log`);
      WA.tauri.window.getCurrentWindow().close();
      return false;
    }
    $("splash-status").textContent = "Listo. Abriendo WorkshopArt...";
    await new Promise((resolve) => setTimeout(resolve, outcome.downloaded || downloaded ? 1500 : 300));
    $("splash").remove();
    return true;
  }

  async function boot() {
    WA.desktopBehaviour();
    WA.installTooltips();
    App.info = await invoke("app_info");
    App.config = App.info.config || {};
    const scale = Number(App.configGet("ui.scale", 100));
    App.scale = [100, 125, 150].includes(scale) ? scale : 100;
    document.documentElement.style.setProperty("--scale", String(App.scale / 100));
    await I18n.load(App.configGet("ui.language", "ES"));

    buildHeader();
    buildStepper();
    buildSteps();
    resetIndicators();
    $("log-toggle").addEventListener("click", () => {
      $("log-box").hidden = !$("log-box").hidden;
      paintLogToggle();
      if (!$("log-box").hidden) $("log-box").scrollTop = $("log-box").scrollHeight;
    });
    $("cancel-btn").addEventListener("click", cancelJob);
    App.setStatus(t("status_ready"), 0, "");
    await listen("job-progress", onJobProgress);
    bindShortcuts();
    bindDrop();
    bindCompactLayout();

    if (!(await runSplash())) return;
    await startLog();
    $("app").hidden = false;
    App.selectStep(0);
    setTimeout(App.checkSystem, 200);
    setTimeout(() => checkForUpdates(false), 4000);
  }

  document.addEventListener("DOMContentLoaded", () => {
    boot().catch((error) => {
      document.body.append(el("pre.c-danger", { text: "WorkshopArt: " + errorText(error), style: { padding: "20px" } }));
    });
  });
})();
