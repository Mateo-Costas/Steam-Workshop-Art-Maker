// Step 2: AI model, colour adjustments and the processing actions
// (steps/step_process.py, ui/color_preview.py and logic/processing.py of the
// Python build).
(function () {
  "use strict";

  const { invoke, el, t, extension } = WA;

  const DEBOUNCE_MS = 300;
  const PREVIEWABLE = [".gif", ".jpg", ".jpeg", ".png", ".bmp", ".webp"];
  /** GIFs never go past 50 FPS (gif_utils.MAX_GIF_FPS). */
  const MAX_GIF_FPS = 50;

  // Ranges come from the engine (color::RANGES), App.info.colors.ranges.
  const SLIDERS = [
    { key: "contrast", fmt: "{v:.1f}", color: "var(--accent)" },
    { key: "saturation", fmt: "{v:.1f}", color: "var(--accent)" },
    { key: "vibrance", fmt: "{v:.2f}", color: "#a855f7" },
    { key: "sharpness", fmt: "{v:.2f}", color: "#f59e0b" },
    { key: "temperature", fmt: "{v:+.2f}", color: "#ef4444" },
  ];

  // Values that outlive a rebuild of the step (the Python app kept them as tk
  // variables); they start where the user left them (config ui.colors).
  const adjust = { contrast: 1.5, saturation: 1.3, vibrance: 0, sharpness: 0, temperature: 0 };
  let savedLoaded = false;
  /** Slider widgets of the current build, by key: { input, paint }. */
  let sliders = {};
  let useGpu = true;
  let enhanceColors = true;
  let chosenModel = "";

  let modelSelect = null;
  let scoresLine = null;
  let previewBox = null;

  App.adjustments = () => ({ ...adjust });
  App.useGpu = () => useGpu;
  App.enhanceColors = () => enhanceColors;
  /** Model id chosen in the selector ("" when there are no models). */
  App.selectedModel = () => (modelSelect ? modelSelect.value : "");

  App.gpuMode = () => (useGpu ? `GPU (${(App.system && App.system.gpu && App.system.gpu_info) || "GPU"})` : "CPU");

  function modelEntry(id) {
    return ((App.system && App.system.models) || []).find((m) => m.id === id);
  }

  // ------------------------------------------------------------------ build
  function build(target) {
    if (!savedLoaded) {
      Object.assign(adjust, App.info.colors.saved);
      savedLoaded = true;
    }
    modelSelect = el("select", { "aria-label": t("ai_model") });
    modelSelect.addEventListener("change", () => {
      chosenModel = modelSelect.value;
      showScores();
    });
    scoresLine = el("div.caption.secondary.model-scores");
    previewBox = el("div.color-preview", {}, hint());

    const engine = el("div.panel", {},
      el("div.section-label", { dataset: { i18n: "ai_model" } }),
      el("div.field", {}, modelSelect),
      scoresLine,
      el("div.section-label", { dataset: { i18n: "processing_section" } }),
      el("div.field", { dataset: { i18nTip: "tip_use_gpu" } },
        WA.switchBox(t("use_gpu"), useGpu, (on) => (useGpu = on), "var(--success)")),
      el("div.field", { dataset: { i18nTip: "tip_enhance_colors" } },
        WA.checkBox(t("enhance_colors"), enhanceColors, (on) => (enhanceColors = on))));

    const adjustments = el("div.panel", {},
      el("div.section-label", { dataset: { i18n: "live_preview" } }),
      previewBox,
      el("div.section-label", { dataset: { i18n: "color_adjustments" } }),
      styleChips(),
      ...SLIDERS.map(sliderRow));

    const actions = [
      ["process_ai", "accent", processAi],
      ["colors_only", "success", colorsOnly],
      ["mp4_to_gif", "warning", convertDialog],
      ["enhance_animation", "orange", rifeDialog],
      ["download_models", "tertiary", downloadModels],
    ];
    target.replaceChildren(
      el("div.columns", {}, engine, adjustments),
      el("div.action-row", {}, ...actions.map(([key, cls, action]) => el("button.btn." + cls, {
        type: "button",
        dataset: { i18n: key, i18nTip: "tip_" + key },
        onclick: action,
      }))));
    if (App.system) {
      fillOptions(App.system.models);
      selectModel(chosenModel);
    }
  }

  /** One-click looks (color::PRESETS); texts: color_style_<key>, tip_color_style_<key>. */
  function styleChips() {
    return el("div.style-chips", {}, ...App.info.colors.styles.map((key) => el("button.btn.outline.tiny", {
      type: "button",
      dataset: { i18n: "color_style_" + key, i18nTip: "tip_color_style_" + key },
      onclick: () => applyStyle(key),
    })));
  }

  /** apply_color_preset: move the five sliders to the look (the backend logs it). */
  async function applyStyle(key) {
    let values;
    try {
      values = await invoke("color_style", { key });
    } catch (error) {
      App.log("ERROR", WA.errorText(error));
      return;
    }
    Object.assign(adjust, values);
    Object.entries(sliders).forEach(([name, { input, paint }]) => {
      input.value = adjust[name];
      paint();
    });
    schedulePreview();
    saveColors();
  }

  /**
   * Remember the sliders (ui.colors). The Python app saved 800 ms after the
   * last move and again on closing; saving when a slider is let go (its
   * "change" event) or a style is picked leaves nothing pending at close.
   */
  function saveColors() {
    invoke("save_colors", { values: { ...adjust } }).catch((error) => {
      App.log("WARNING", "No se pudieron guardar los ajustes de color: " + WA.errorText(error));
    });
  }

  function sliderRow({ key, fmt, color }) {
    const [, min, max] = App.info.colors.ranges.find(([name]) => name === key);
    const value = el("span.caption.muted");
    const input = el("input", { type: "range", min, max, step: "any", "aria-label": t(key) });
    input.value = adjust[key];
    input.style.setProperty("--fill", color);
    const paint = () => {
      value.textContent = I18n.format(fmt, { v: adjust[key] });
      WA.setPct(input);
    };
    input.addEventListener("input", () => {
      adjust[key] = Number(input.value);
      paint();
      schedulePreview();
    });
    input.addEventListener("change", saveColors);
    sliders[key] = { input, paint };
    paint();
    return el("div.slider-row", {},
      el("div.labels", {}, el("span.small", { dataset: { i18n: key } }), value),
      input);
  }

  // ----------------------------------------------------------------- models
  function fillOptions(models) {
    modelSelect.replaceChildren(...models.map((m) => el("option", {
      value: m.id,
      text: `${m.id} - ${t("model_desc_" + m.id, null, m.description || m.id)}`,
    })));
    selectModel("");
  }

  /** Select `id` if it is installed; otherwise leave the selector empty. */
  function selectModel(id) {
    const known = [...modelSelect.options].some((o) => o.value === id);
    modelSelect.value = known ? id : "";
    chosenModel = modelSelect.value;
    scoresLine.textContent = "";
    if (known) showScores();
  }

  /** update_model_combo: "id - description" entries, then the anime choice picks one. */
  function fillModels(system) {
    if (!modelSelect) return;
    fillOptions(system.models);
    if (system.models.length) App.setContentIsAnime(App.configGet("ui.is_anime", true) !== false);
  }

  function showScores() {
    const info = modelEntry(modelSelect.value);
    if (!info) return;
    const score = (v) => (v === null || v === undefined ? "?" : v);
    scoresLine.textContent = t("model_scores", { q: score(info.quality_score), s: score(info.speed_score) });
  }

  /** set_content_is_anime: save the answer and select the best installed model for it. */
  App.setContentIsAnime = async function (isAnime) {
    const chosen = await invoke("choose_model", { isAnime });
    if (chosen && modelSelect) selectModel(chosen);
  };

  // ---------------------------------------------------------- live preview
  let previewTimer = null;
  let previewJob = 0;
  let animTimer = null;

  function hint() {
    return el("div.caption.muted.hint", { text: t("preview_no_file") });
  }

  function stopAnimation() {
    clearTimeout(animTimer);
    animTimer = null;
  }

  function schedulePreview() {
    clearTimeout(previewTimer);
    previewTimer = setTimeout(renderPreview, DEBOUNCE_MS);
  }

  function resetPreview() {
    stopAnimation();
    previewBox.replaceChildren(hint());
  }

  async function renderPreview() {
    previewTimer = null;
    const box = previewBox;
    const file = App.file;
    if (!file || !PREVIEWABLE.includes(extension(file.path))) {
      resetPreview();
      return;
    }
    const job = ++previewJob;
    let buffer;
    try {
      buffer = await invoke("color_preview", { path: file.path, adjust: { ...adjust } });
    } catch (error) {
      if (job === previewJob && box === previewBox) resetPreview();
      return;
    }
    if (job !== previewJob || box !== previewBox) return;
    const view = new DataView(buffer);
    const [w, h, count, delay] = [0, 4, 8, 12].map((at) => view.getUint32(at, true));
    if (!w || !h || !count) {
      resetPreview();
      return;
    }
    const canvas = el("canvas", { width: w, height: h });
    const ctx = canvas.getContext("2d");
    const frameBytes = w * h * 4;
    const frames = [];
    for (let i = 0; i < count; i++) {
      frames.push(new ImageData(new Uint8ClampedArray(buffer, 16 + i * frameBytes, frameBytes), w, h));
    }
    stopAnimation();
    box.replaceChildren(canvas);
    let index = 0;
    ctx.putImageData(frames[0], 0, 0);
    if (frames.length > 1) {
      const step = () => {
        if (!canvas.isConnected) return;
        index = (index + 1) % frames.length;
        ctx.putImageData(frames[index], 0, 0);
        animTimer = setTimeout(step, Math.max(20, delay));
      };
      animTimer = setTimeout(step, Math.max(20, delay));
    }
  }

  // --------------------------------------------------------------- actions
  /** After a job: the new file becomes the current one (show_file_info). */
  async function adopt(result) {
    if (result) await App.loadFile(result.path);
  }

  /** process_full_ai: AI upscale, then the colour sliders when enabled. */
  async function processAi() {
    if (!App.requireFile()) return;
    const model = App.selectedModel();
    if (!model) {
      Dialogs.warn(t("warning_title"), t("select_model_first"));
      return;
    }
    const mode = App.gpuMode();
    const enhance = enhanceColors;
    const title = t("process_ai");
    const info = modelEntry(model);
    const ok = await Dialogs.ask(title, t("confirm_ai", {
      file: App.file.name,
      model: (info && info.name) || model,
      mode,
      colors: enhance ? t("yes") : t("no"),
    }));
    if (!ok) return;
    const result = await App.runJob(title, "🤖", "job_ai", {
      source: App.file.path, model, useGpu, enhance, adjust: { ...adjust }, mode,
    });
    if (!result) return;
    await adopt(result);
    if (result.report !== null && result.report !== undefined) invoke("open_report", { id: result.report });
    Dialogs.info(title, t("ai_done", { file: WA.baseName(result.path), mb: result.size_mb }));
  }

  /** enhance_colors_only: the sliders on the current GIF or image, no AI. */
  async function colorsOnly() {
    if (!App.requireFile()) return;
    if (App.isVideo()) {
      Dialogs.warn(t("colors_only"), t("colors_need_gif"));
      return;
    }
    await adopt(await App.runJob(t("colors_only"), "🎨", "job_colors", { source: App.file.path, adjust: { ...adjust } }));
  }

  /** convert_mp4_to_gif: fps, trim and size, then the conversion job. */
  async function convertDialog() {
    if (!App.requireFile()) return;
    const file = App.file;
    const title = t("mp4_to_gif");
    if (!App.isVideo()) {
      Dialogs.warn(title, t("not_a_video"));
      return;
    }
    const info = file.info;
    if (!info) {
      Dialogs.error(title, file.error || t("preview_unavailable"));
      return;
    }
    const duration = Math.max(0.5, info.duration_s || 10);
    const steamWidth = Math.trunc(Number(App.configGet("steam_profile.width", 638)));
    const pyRound = (x) => {
      const floor = Math.floor(x);
      const diff = x - floor;
      return diff > 0.5 || (diff === 0.5 && floor % 2 !== 0) ? floor + 1 : floor;
    };
    let fpsText = String(Math.min(24, Math.max(1, pyRound(info.fps || 24))));
    let start = 0;
    let end = duration;
    let shrink = true;
    let colors = false;

    const readFps = () => {
      const value = Number(fpsText.trim());
      if (fpsText.trim() === "" || !Number.isFinite(value)) return null;
      return Math.max(1, Math.min(MAX_GIF_FPS, Math.trunc(value)));
    };

    const options = await Dialogs.modal({
      title: t("convert_title"),
      width: 480,
      height: 560,
      build: (body) => {
        body.classList.add("dialog-form");
        const radios = [12, 15, 20, 24, 30].map((n) =>
          WA.radioBox("fps", String(n), String(n), fpsText === String(n), (v) => {
            fpsText = v;
            custom.value = v;
            refresh();
          }));
        const custom = el("input", { type: "text", value: fpsText, "aria-label": t("custom_fps") });
        custom.addEventListener("input", () => {
          fpsText = custom.value;
          radios.forEach((r) => (r.input.checked = r.input.value === fpsText));
          refresh();
        });
        const startInput = el("input", { type: "range", min: 0, max: duration, step: "any", "aria-label": t("trim") });
        const endInput = el("input", { type: "range", min: 0, max: duration, step: "any", "aria-label": t("trim") });
        startInput.value = start;
        endInput.value = end;
        const trimLine = el("div.caption.secondary");
        const estimate = el("div.caption.muted", { style: { marginTop: "10px" } });
        startInput.addEventListener("input", () => { start = Number(startInput.value); refresh(); });
        endInput.addEventListener("input", () => { end = Number(endInput.value); refresh(); });

        function refresh() {
          if (end - start < 0.5) {
            end = Math.min(duration, start + 0.5);
            endInput.value = end;
          }
          WA.setPct(startInput);
          WA.setPct(endInput);
          trimLine.textContent = t("trim_range", { a: start, b: end, d: end - start });
          const fps = readFps();
          if (fps === null) {
            estimate.textContent = t("invalid_fps");
            return;
          }
          const width = shrink ? steamWidth : info.width;
          const scale = (Math.min(width, info.width) / steamWidth) ** 2;
          estimate.textContent = t("size_estimate", { mb: (end - start) * fps * 0.02 * scale });
        }

        body.append(
          el("div.subheading.c-accent", { text: file.name, style: { overflowWrap: "anywhere" } }),
          el("div.caption.secondary", { text: I18n.format("{w}x{h} · {fps:.1f} FPS · {d:.1f} s", { w: info.width, h: info.height, fps: info.fps, d: duration }) }),
          el("div.subheading.heading-row", { text: t("gif_fps") }),
          el("div.fps-row", {}, ...radios),
          el("div.row", { style: { marginTop: "6px" } }, el("span.small", { text: t("custom_fps") }), custom),
          el("div.subheading.heading-row", { text: t("trim") }),
          startInput, endInput, trimLine,
          el("div.subheading.heading-row", { text: t("gif_size") }),
          WA.checkBox(t("shrink_to_steam", { w: steamWidth }), shrink, (on) => { shrink = on; refresh(); }),
          el("div.caption.muted", { text: t("shrink_hint") }),
          el("div", { style: { marginTop: "8px" } }, WA.checkBox(t("apply_color_sliders"), colors, (on) => (colors = on))),
          estimate);
        refresh();
      },
      buttons: [
        { text: t("cancel_btn"), cls: "outline", value: undefined },
        {
          text: t("convert_btn"),
          cls: "accent",
          onClick: (close) => {
            const fps = readFps();
            if (fps === null) {
              Dialogs.warn(t("gif_fps"), t("invalid_fps"));
              return;
            }
            close({
              fps,
              start: start > 0.05 ? start : null,
              end: end < duration - 0.05 ? end : null,
              max_width: shrink ? steamWidth : 1920,
              colors,
              adjust: { ...adjust },
            });
          },
        },
      ],
    });
    if (!options) return;
    await adopt(await App.runJob(title, "🎬", "job_convert", { source: file.path, options }));
  }

  /** download_rife: RIFE is downloaded (once, verified) the first time it is used. */
  async function downloadRife(title, mb) {
    if (!(await Dialogs.ask(title, t("rife_download_confirm", { mb })))) return false;
    return (await App.runJob(title, "📥", "job_download_rife", {})) === true;
  }

  /** enhance_animation: RIFE frame interpolation (2x or 4x frames). */
  async function rifeDialog() {
    if (!App.requireFile()) return;
    const title = t("enhance_animation");
    if (App.isImage()) {
      Dialogs.warn(title, t("rife_needs_animation"));
      return;
    }
    const { model, downloadMb } = await invoke("rife_info");
    if (!model) {
      if (await downloadRife(title, downloadMb)) rifeDialog();
      return;
    }
    const source = App.file.path;
    let multiply = 2;
    let tta = false;
    const go = await Dialogs.modal({
      title,
      width: 440,
      height: 300,
      build: (body) => {
        const segmented = el("div.segmented", {}, ...[2, 4].map((n) => el("button", {
          type: "button",
          text: String(n),
          style: { width: "48px" },
          onclick: () => {
            multiply = n;
            [...segmented.children].forEach((b) => b.classList.toggle("active", b.textContent === String(n)));
          },
        })));
        segmented.firstChild.classList.add("active");
        body.append(
          el("div.heading", { text: `RIFE · ${model}`, style: { textAlign: "center", marginBottom: "10px" } }),
          el("div.row", { style: { justifyContent: "space-between", margin: "4px 0" } },
            el("span.small", { text: t("rife_multiplier") }), segmented),
          el("div", { style: { margin: "6px 0" } }, WA.switchBox(t("rife_tta"), false, (on) => (tta = on))),
          el("div.caption.muted", { text: t("rife_fps_note"), style: { marginTop: "4px" } }));
      },
      buttons: [
        { text: t("cancel_btn"), cls: "outline", value: false },
        { text: t("apply_rife"), cls: "orange", value: true },
      ],
    });
    if (!go) return;
    await adopt(await App.runJob(title, "✨", "job_rife", { source, multiply, tta, useGpu }));
  }

  /** download_models: Real-ESRGAN and Real-CUGAN after confirmation. */
  async function downloadModels() {
    const title = t("download_models");
    if (!(await Dialogs.ask(title, t("download_models_confirm")))) return;
    const result = await App.runJob(title, "📥", "job_download_models", {});
    if (!result) return;
    if (result.ok) {
      Dialogs.info(title, t("models_ready_msg", { n: result.models.length, path: result.dir }));
      App.checkSystem();
    } else {
      Dialogs.error(title, t("models_download_failed"));
    }
  }

  App.steps[1] = {
    build,
    onShow: schedulePreview,
    onFile: () => {
      if (App.current === 1) schedulePreview();
    },
    onSystem: fillModels,
  };
})();
