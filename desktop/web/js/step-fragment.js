// Step 3: choose a Steam showcase preset and fragment (steps/step_fragment.py
// and logic/fragmentation.py of the Python build).
(function () {
  "use strict";

  const { invoke, el, t } = WA;

  /** Steam rejects files over 5 MB (processing.common.STEAM_MAX_BYTES). */
  const STEAM_MAX_MB = 5;

  /** Catalogue sections: title key and preset keys, in the Python order. */
  const SECTIONS = [
    ["section_workshop_banner", ["workshop_5part"]],
    ["section_artwork", ["artwork_2part", "featured_630", "artwork_single_630", "artwork_4grid", "panorama_5_630"]],
    ["section_screenshot", ["screenshot_638", "screenshot_4grid"]],
    ["section_workshop_grid", ["workshop_5slot_150", "workshop_5slot_119"]],
  ];

  let presets = {};
  let selected = "workshop_5part";

  /** Translated display name of a preset (preset_title). */
  App.presetTitle = (key) => t("preset_" + key, null, (presets[key] && presets[key].desc) || key);

  /** Human description of a preset's pixel layout (preset_dimensions). */
  function presetDimensions(cfg) {
    const widths = cfg.parts.map((p) => p.width);
    const height = cfg.fixed_h;
    if (!height) return t("dims_free_height", { widths: widths.join(" + ") });
    if (widths.length === 1) return `${widths[0]} × ${height} px`;
    const text = new Set(widths).size === 1
      ? `${widths.length} × ${widths[0]} × ${height} px`
      : `${widths.join(" + ")} × ${height} px`;
    return `${text}  ·  total ${cfg.total_w} × ${height}`;
  }

  // ------------------------------------------------------------------ build
  function build(target) {
    selected = "workshop_5part";
    const catalogue = el("div.panel.catalogue", { role: "radiogroup" });
    const buttons = [
      ["fragment_now", "danger", "tip_fragment_steam", () => fragment(selected)],
      ["open_preview", "accent", "tip_open_preview", () => openPreview(selected)],
      ["pipeline_one_click", "purple", "tip_pipeline", () => pipeline(selected)],
      ["optimize_size", "success", "tip_optimize_size", optimize],
    ];
    target.replaceChildren(catalogue, el("div.action-row", {}, ...buttons.map(([key, cls, tip, action]) =>
      el("button.btn." + cls, {
        type: "button",
        dataset: key === "pipeline_one_click" ? { i18n: key, prefix: "⚡ ", i18nTip: tip } : { i18n: key, i18nTip: tip },
        onclick: action,
      }))));
    fillCatalogue(catalogue);
  }

  async function fillCatalogue(catalogue) {
    const list = await invoke("presets_list");
    presets = Object.fromEntries(list.map((p) => [p.key, p]));
    const cards = [];
    for (const [titleKey, keys] of SECTIONS) {
      catalogue.append(el("div.caption.muted.section-title", { text: t(titleKey) }));
      for (const key of keys) {
        if (!presets[key]) continue;
        const card = presetCard(key, cards);
        cards.push(card);
        catalogue.append(card);
      }
    }
  }

  function presetCard(key, cards) {
    const radio = el("input", { type: "radio", name: "preset", value: key });
    radio.checked = key === selected;
    const note = t("note_" + key, null, "");
    const card = el("label.preset-card" + (radio.checked ? ".selected" : ""), {},
      el("div.top", {},
        radio,
        el("span.small", { text: App.presetTitle(key) }),
        key === "workshop_5part" ? el("span.badge", { text: t("most_used") }) : null),
      el("div.caption.c-accent.dims", { text: presetDimensions(presets[key]) }),
      note ? el("div.caption.muted.note", { text: note }) : null);
    radio.addEventListener("change", () => {
      if (!radio.checked) return;
      selected = key;
      cards.forEach((c) => c.classList.toggle("selected", c === card));
    });
    return card;
  }

  // --------------------------------------------------------------- actions
  /** fragment_with_preset: cut the current file into the parts of `preset`. */
  async function fragment(preset) {
    if (!App.requireFile()) return;
    const result = await App.runJob(t("fragment_now"), "✂️", "job_fragment", { source: App.file.path, preset });
    if (result) App.showFragmentResult(result);
  }

  /** _open_fragment_preview: the layout preview window for the current file. */
  async function openPreview(preset) {
    if (!App.requireFile()) return;
    try {
      await invoke("open_fragment_preview", { source: App.file.path, preset });
    } catch (error) {
      Dialogs.error(t("open_preview"), WA.errorText(error));
    }
  }

  /** run_full_pipeline: AI (if a model is installed) + colours + fragments. */
  async function pipeline(preset) {
    if (!App.requireFile()) return;
    const model = App.selectedModel();
    const useAi = Boolean(model);
    // Colour adjustments work on GIFs and images: a video needs the AI step first.
    const enhance = App.enhanceColors() && (useAi || !App.isVideo());
    const steps = [];
    if (useAi) steps.push(t("pipeline_step_ai", { model }));
    if (enhance) steps.push(t("pipeline_step_colors"));
    steps.push(t("pipeline_step_fragment", { preset: App.presetTitle(preset) }));
    const title = t("pipeline_one_click");
    const ok = await Dialogs.ask(title, t("pipeline_confirm", {
      steps: steps.map((s, i) => `${i + 1}. ${s}`).join("\n"),
    }));
    if (!ok) return;
    const result = await App.runJob(title, "⚡", "job_pipeline", {
      source: App.file.path, preset, model: useAi ? model : null,
      useGpu: App.useGpu(), enhance, adjust: App.adjustments(),
    });
    if (!result) return;
    await App.loadFile(result.source);
    App.showFragmentResult(result);
  }

  /** optimize_to_steam_limit: re-encode chosen GIFs together under a size cap. */
  async function optimize() {
    const title = t("optimize_size");
    const picked = await WA.pickFiles({
      title: t("pick_gifs_to_optimize"),
      multiple: true,
      directory: false,
      defaultPath: App.file ? WA.dirName(App.file.path) : undefined,
      filters: [{ name: "GIF", extensions: ["gif"] }],
    });
    const files = Array.isArray(picked) ? picked : picked ? [picked] : [];
    if (!files.length) return;
    const maxMb = await Dialogs.askFloat(title, t("ask_max_mb"), { initial: 5.0, min: 0.5, max: 20.0 });
    if (maxMb === null) return;
    const rows = await App.runJob(title, "🎯", "job_optimize", { files, maxMb });
    if (!rows) return;
    const report = rows.map((r) => (r.after_mb === null
      ? `❌ ${r.name}`
      : `✅ ${r.name}: ${I18n.fixed(r.before_mb, 2)} → ${I18n.fixed(r.after_mb, 2)} MB`)).join("\n");
    if (rows.every((r) => r.path)) {
      Dialogs.info(title, report + "\n\n" + t("saved_in", { path: WA.dirName(rows[0].path) }));
    } else {
      Dialogs.warn(title, report + "\n\n" + t("optimize_failed"));
    }
  }

  // ---------------------------------------------------------- result dialog
  /** show_fragment_result: the fragments, the console snippet and the upload actions. */
  App.showFragmentResult = async function ({ source, preset, fragments }) {
    const info = await invoke("fragments_info", { source, preset });
    const js = info.js;
    const totalMb = fragments.reduce((sum, f) => sum + f.size_mb, 0);
    const folder = fragments.length ? WA.dirName(fragments[0].path) : info.dir;

    await Dialogs.modal({
      title: t("fragments_ready"),
      width: 660,
      height: 560,
      build: (body) => {
        body.classList.add("result-dialog");
        body.append(
          el("div.heading", { text: App.presetTitle(preset), style: { textAlign: "center" } }),
          el("div.caption.secondary", { text: t("fragments_summary", { n: fragments.length, mb: totalMb }), style: { textAlign: "center" } }),
          el("div.mono-box.file-lines", {}, ...fragments.map((f) => el("div", {
            text: `${f.size_mb <= STEAM_MAX_MB ? "✅" : "❌"}  ${f.name}  —  ${I18n.fixed(f.size_mb, 2)} MB`,
          }))),
          el("div.small.pre", { text: t("js_instructions") }),
          el("textarea.mono-box", { readonly: true, rows: 5, text: js, "aria-label": "JavaScript" }),
          ...(preset === "artwork_2part" ? [el("div.caption.c-warning", { text: t("artwork_2part_hint") })] : []));
      },
      buttons: [
        {
          text: t("copy_js"),
          cls: "accent",
          onClick: async (_close, button) => {
            await WA.copyText(js);
            button.textContent = t("copied");
            setTimeout(() => {
              if (button.isConnected) button.textContent = t("copy_js");
            }, 2000);
          },
        },
        { text: t("open_fragments_folder"), cls: "accent", onClick: () => folder && invoke("open_path", { path: folder }) },
        { text: t("open_workshop"), cls: "accent", onClick: () => invoke("open_url", { url: App.info.steam_upload_url }) },
        {
          text: t("upload_tool"),
          cls: "green",
          onClick: (close) => {
            close();
            App.openUploadTool(fragments.map((f) => f.path), preset);
          },
        },
        { text: t("close_btn"), cls: "tertiary push", value: undefined },
      ],
    });
  };

  App.steps[2] = { build };
})();
