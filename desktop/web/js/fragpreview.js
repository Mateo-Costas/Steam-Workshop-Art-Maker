// Fragment preview (fragment_preview.py): the source filled and centre-
// cropped to the preset's canvas, cut into its parts and laid out with the
// profile grid's gaps, under a bar with the preset title and, optionally, the
// user's Steam name and avatar. The geometry comes from the backend
// (PreviewLayout, tested against the Python _Layout); the page only places it.
(function () {
  "use strict";

  const { invoke, el, t, errorText } = WA;
  const $ = (id) => document.getElementById(id);

  // fragment_preview.py constants.
  const PAD = 18;
  const GAP = 4;
  const BAR_H = 40;
  const NAME_CHARS = 24;

  let data = null;        // fragment_preview_data
  let titles = {};        // preset key -> title
  let picture = "";       // URL of the image, GIF or video animation shown
  let profile = { name: null, avatar: null };
  let profileJob = 0;

  const presetTitle = (preset) => t("preset_" + preset.key, null, preset.desc || preset.key);

  // ---------------------------------------------------------------- stage
  /** The parts: copies of the picture, each showing its own slice of the
   *  canvas (ImageOps.fit: cover, centred). An animation stays in step
   *  across copies. */
  function parts(layout, top) {
    const [cw, ch] = layout.canvas;
    let x = PAD;
    return layout.parts.map(([left, width]) => {
      const img = el("img", {
        src: picture, alt: "", draggable: "false",
        style: { left: -left + "px", width: cw + "px", height: ch + "px" },
      });
      const part = el("div.part", { style: { left: x + "px", top: top + "px", width: width + "px", height: ch + "px" } }, img);
      x += width + GAP;
      return part;
    });
  }

  function render(preset, layout) {
    const stage = $("stage");
    stage.style.width = layout.width + "px";
    stage.style.height = layout.height + "px";
    $("stage-title").textContent = titles[preset.key].toUpperCase();
    const name = profile.name ? Array.from(profile.name).slice(0, NAME_CHARS).join("") : "";
    $("user-name").textContent = name;
    $("avatar").hidden = !(name && profile.avatar);
    if (profile.avatar) $("avatar").src = profile.avatar;

    stage.querySelectorAll(".part").forEach((node) => node.remove());
    stage.append(...parts(layout, BAR_H + PAD));
    fit(layout);
  }

  /** Window size: the wider of the bar and the picture, like the Tk window. */
  function fit(layout) {
    const bar = $("bar");
    bar.classList.add("measure");
    const barWidth = bar.offsetWidth;
    bar.classList.remove("measure");
    const width = Math.max(barWidth, layout.width);
    invoke("fit_window", { width, height: bar.offsetHeight + layout.height, title: t("open_preview") + " - WorkshopArt" })
      .catch(() => {});
  }

  async function changePreset() {
    const key = $("preset").value;
    try {
      const answer = await invoke("fragment_preview_layout", { preset: key, width: data.width, height: data.height });
      if ($("preset").value !== key) return;
      data.preset = answer.preset;
      data.layout = answer.layout;
      render(data.preset, data.layout);
    } catch (error) {
      $("status").textContent = errorText(error);
    }
  }

  // -------------------------------------------------------------- profile
  async function loadProfile() {
    const raw = $("profile").value.trim();
    if (!raw) return;
    const job = ++profileJob;
    const status = $("status");
    status.textContent = t("profile_checking");
    const answer = await invoke("steam_profile", { raw, withLevel: false, withAvatar: true });
    if (job !== profileJob) return;
    if (answer.error) {
      status.textContent = t(answer.error, { err: answer.detail || "" });
      return;
    }
    profile = { name: answer.name, avatar: answer.avatar };
    status.textContent = "";
    render(data.preset, data.layout);
  }

  // ----------------------------------------------------------------- boot
  async function fail(args, error) {
    const name = args && args.source ? WA.baseName(args.source) : "";
    await invoke("fit_window", { width: 480, height: 200, title: t("open_preview") + " - WorkshopArt" }).catch(() => {});
    await Dialogs.error(t("open_preview"), t("preview_load_failed", { file: name, err: errorText(error) }));
    WA.tauri.window.getCurrentWindow().close();
  }

  async function boot() {
    await WA.bootWindow();
    I18n.apply();
    let args = null;
    try {
      args = await invoke("window_args");
      const [list, loaded] = await Promise.all([
        invoke("presets_list"),
        invoke("fragment_preview_data", { source: args.source, preset: args.preset }),
      ]);
      data = loaded;
      titles = Object.fromEntries(list.map((p) => [p.key, presetTitle(p)]));
      $("preset").replaceChildren(...list.map((p) => el("option", { value: p.key, text: titles[p.key] })));
      $("preset").value = data.preset.key;
    } catch (error) {
      await fail(args, error);
      return;
    }
    picture = WA.fileUrl(data.animation || data.source);
    $("preset").addEventListener("change", changePreset);
    $("show-profile").addEventListener("click", loadProfile);
    render(data.preset, data.layout);
  }

  boot();
})();
