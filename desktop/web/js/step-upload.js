// Step 4: get the generated fragments onto Steam (steps/step_upload.py and
// logic/upload.py of the Python build).
(function () {
  "use strict";

  const { invoke, el, t } = WA;

  /** Steam rejects files over 5 MB (processing.common.STEAM_MAX_BYTES). */
  const STEAM_MAX_MB = 5;

  let list = null;
  let refreshing = 0;

  /** Fragments, preset and console snippet of the current file (none without a file). */
  const currentFragments = () => invoke("fragments_info", { source: App.file ? App.file.path : null, preset: null });

  /** _launch_upload_tool: the Upload Tool window with these fragments preloaded. */
  App.openUploadTool = async function (files, preset) {
    try {
      await invoke("open_upload_tool", { files, preset: preset || null });
    } catch (error) {
      Dialogs.error(t("upload_tool"), WA.errorText(error));
    }
  };

  // ------------------------------------------------------------------ build
  function build(target) {
    list = el("div.lines.mono-small");
    const buttons = [
      ["open_fragments_folder", "tertiary", "tip_open_folder", openFolder],
      ["copy_js", "accent", "tip_copy_js", copyJs],
      ["open_workshop", "tertiary", "tip_open_workshop", () => invoke("open_url", { url: App.info.steam_upload_url })],
      ["upload_tool", "green", "tip_upload_tool", uploadTool],
      ["validate_profile", "purple", "tip_validate_profile", validateProfile],
      ["export_zip", "purple", "tip_export_zip", exportZip],
    ];
    target.replaceChildren(
      el("div.panel.upload-list", {},
        el("div.list-head", {},
          el("span.subheading", { dataset: { i18n: "fragments_ready" } }),
          el("button.btn.outline.small", { type: "button", dataset: { i18n: "refresh_fragments" }, onclick: refresh })),
        list),
      el("div.panel.guide", {},
        el("div.subheading", { dataset: { i18n: "manual_upload" } }),
        el("div.caption.secondary.steps", { dataset: { i18n: "manual_steps" } })),
      el("div.button-grid", {}, ...buttons.map(([key, cls, tip, action]) =>
        el("button.btn." + cls, { type: "button", dataset: { i18n: key, i18nTip: tip }, onclick: action }))));
    refresh();
  }

  /** refresh: list the fragments of the current file and the format they were made for. */
  async function refresh() {
    if (!list) return;
    const job = ++refreshing;
    const hint = (key) => list.replaceChildren(el("div.small.muted.hint", { text: t(key) }));
    if (!App.file) {
      hint("no_file_yet");
      return;
    }
    const info = await currentFragments();
    if (job !== refreshing) return;
    if (!info.files.length) {
      hint("no_fragments_yet");
      return;
    }
    list.replaceChildren(
      ...(info.preset ? [el("div.small.c-accent.format", { text: t("format_label", { preset: App.presetTitle(info.preset) }) })] : []),
      ...info.files.map((f) => el("div", {
        text: `${f.size_mb <= STEAM_MAX_MB ? "✅" : "❌"}  ${f.name}  —  ${I18n.fixed(f.size_mb, 2)} MB`,
      })));
  }

  // --------------------------------------------------------------- actions
  async function openFolder() {
    if (!App.file) return;
    const info = await currentFragments();
    if (info.dir) invoke("open_path", { path: info.dir });
    else App.setStatus(t("no_fragments_yet"), null, "ℹ️");
  }

  /** _copy_steam_js: the console snippet for the current fragments (Workshop if unknown). */
  async function copyJs() {
    const info = await currentFragments();
    await WA.copyText(info.js);
    App.setStatus(t("js_copied"), null, "📋");
  }

  async function uploadTool() {
    const info = await currentFragments();
    App.openUploadTool(info.files.map((f) => f.path), info.preset);
  }

  /** validate_steam_profile: public profile and level 10+ (needed for showcases). */
  function validateProfile() {
    let entry;
    let result;
    let asked = 0;
    const show = (text, cls) => {
      result.textContent = text;
      result.className = "small pre result " + (cls || "secondary");
    };
    async function validate() {
      const raw = entry.value.trim();
      if (!raw) return;
      const job = ++asked;
      // Only steamcommunity.com profiles are fetched.
      if (!(await invoke("steam_profile_url", { raw }))) {
        if (job === asked && result.isConnected) show("❌ " + t("profile_bad_url"), "c-danger");
        return;
      }
      if (job !== asked) return;
      App.configSet("ui.steam_vanity", raw);
      show(t("profile_checking"));
      let answer;
      try {
        answer = await invoke("steam_profile", { raw, withLevel: true, withAvatar: false });
      } catch (error) {
        answer = { error: null, detail: WA.errorText(error) };
      }
      if (job !== asked || !result.isConnected) return;
      if (answer.error || !answer.name) {
        const message = answer.error ? t(answer.error, { err: answer.detail || "" }) : answer.detail;
        show("❌ " + message, "c-danger");
        return;
      }
      const lines = [t("profile_found", { name: answer.name })];
      let cls = "secondary";
      if (answer.level === null || answer.level === undefined) {
        lines.push(t("profile_level_unknown"));
      } else if (answer.level >= 10) {
        lines.push(t("profile_level_ok", { level: answer.level }));
        cls = "c-success";
      } else {
        lines.push(t("profile_level_low", { level: answer.level }));
        cls = "c-warning";
      }
      show(lines.join("\n"), cls);
    }
    Dialogs.modal({
      title: t("validate_profile"),
      width: 460,
      height: 280,
      build: (body) => {
        body.classList.add("profile-dialog");
        entry = el("input", { type: "text", autofocus: true, spellcheck: "false", "aria-label": t("profile_prompt") });
        entry.value = App.configGet("ui.steam_vanity", "");
        entry.addEventListener("keydown", (e) => {
          if (e.key === "Enter") validate();
        });
        result = el("div.small.pre.result");
        body.append(el("div.small", { text: t("profile_prompt") }), entry, result,
          el("button.btn.accent", { type: "button", text: t("validate_btn"), onclick: validate }));
      },
    });
  }

  /** export_steam_pack: the current fragments plus upload instructions in a ZIP. */
  async function exportZip() {
    if (!App.requireFile()) return;
    const title = t("export_zip");
    const info = await currentFragments();
    if (!info.files.length) {
      Dialogs.warn(title, t("no_fragments_yet"));
      return;
    }
    const readme = t("zip_readme", {
      preset: info.preset ? App.presetTitle(info.preset) : "?",
      count: info.files.length,
      url: App.info.steam_upload_url,
      js: info.js,
    });
    try {
      const path = await invoke("export_zip", { source: App.file.path, readme });
      Dialogs.info(title, t("saved_in", { path }));
    } catch (error) {
      Dialogs.error(title, WA.errorText(error));
    }
  }

  App.steps[3] = { build, onShow: refresh, onFile: refresh };
})();
