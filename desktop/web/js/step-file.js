// Step 1: pick the source file and inspect it (steps/step_file.py and
// logic/files.py of the Python build).
(function () {
  "use strict";

  const { invoke, el, t, extension, VIDEO_EXTS, IMAGE_EXTS, MEDIA_EXTS } = WA;

  /** Largest preview shown (files.py _THUMB); smaller files are not enlarged. */
  const THUMB_W = 375;
  const RECENTS_SHOWN = 5;

  let section = null;
  let recentsRow = null;
  let infoBox = null;
  let animeSwitch = null;

  /** Open the file picker (Ctrl+O) and load the chosen file. */
  App.selectFile = async function () {
    const bare = (list) => list.map((ext) => ext.slice(1));
    const picked = await WA.pickFiles({
      title: t("select_file_btn"),
      multiple: false,
      directory: false,
      filters: [
        { name: t("media_files"), extensions: bare([...MEDIA_EXTS].sort()) },
        { name: "GIF", extensions: ["gif"] },
        { name: t("videos"), extensions: bare([...VIDEO_EXTS].sort()) },
        { name: t("images"), extensions: bare([...IMAGE_EXTS].sort()) },
        { name: t("all_files"), extensions: ["*"] },
      ],
    });
    if (picked) App.loadFile(picked);
  };

  function build(target) {
    section = target;
    const isAnime = App.configGet("ui.is_anime", true) !== false;
    animeSwitch = el("div.segmented", { dataset: { i18nTip: "tip_is_anime" } },
      el("button", { type: "button", dataset: { i18n: "anime_yes" }, onclick: () => chooseAnime(true) }),
      el("button", { type: "button", dataset: { i18n: "anime_no" }, onclick: () => chooseAnime(false) }));
    paintAnime(isAnime);
    recentsRow = el("div.row.recent-row");
    infoBox = el("div.file-info");
    section.replaceChildren(
      el("div.drop-zone",
        {},
        el("div.heading", { dataset: { i18n: "drop_here" } }),
        el("div.caption.muted", { dataset: { i18n: "supported_formats" } }),
        el("button.btn.accent", { type: "button", dataset: { i18n: "select_file_btn", i18nTip: "tip_open_file" }, onclick: App.selectFile })),
      el("div.row.anime-row", {}, el("span.small", { dataset: { i18n: "is_anime_question" } }), animeSwitch),
      recentsRow,
      infoBox);
    refreshRecents();
  }

  function paintAnime(isAnime) {
    const [yes, no] = animeSwitch.children;
    yes.classList.toggle("active", isAnime);
    no.classList.toggle("active", !isAnime);
  }

  function chooseAnime(isAnime) {
    paintAnime(isAnime);
    App.configSet("ui.is_anime", isAnime);
    App.setContentIsAnime(isAnime);
  }

  async function refreshRecents() {
    const row = recentsRow;
    const recents = await invoke("recent_files");
    if (row !== recentsRow) return;
    if (!recents.length) {
      row.replaceChildren();
      return;
    }
    row.replaceChildren(
      el("span.caption.muted", { text: t("recent_files") }),
      ...recents.slice(0, RECENTS_SHOWN).map((path) => el("button.btn.outline.tiny", {
        type: "button",
        text: WA.baseName(path),
        dataset: { tip: path },
        onclick: () => App.loadFile(path),
      })));
  }

  // ------------------------------------------------------------ file panel
  function placeholder(key) {
    return el("div.placeholder.small.muted", { text: t(key) });
  }

  /** Native preview: the web view plays GIFs and most videos itself. */
  function preview(file) {
    const box = el("div.file-preview");
    const ext = extension(file.path);
    const unavailable = () => box.replaceChildren(placeholder("preview_unavailable"));
    if (file.kind === "gif" || (file.kind === "image" && IMAGE_EXTS.includes(ext))) {
      const img = el("img", { alt: "", draggable: "false" });
      img.addEventListener("error", unavailable, { once: true });
      img.addEventListener("load", () => box.replaceChildren(img), { once: true });
      img.src = WA.fileUrl(file.path);
      box.append(placeholder("loading_preview"));
    } else if (file.kind === "video") {
      const video = el("video", { muted: "", loop: "", autoplay: "", playsinline: "", disablepictureinpicture: "" });
      video.muted = true;
      video.addEventListener("loadeddata", () => box.replaceChildren(video), { once: true });
      video.addEventListener("error", () => posterFallback(file.path, box, unavailable), { once: true });
      video.src = WA.fileUrl(file.path);
      box.append(placeholder("loading_preview"));
    }
    return box;
  }

  /** Videos the web view cannot decode (AVI, some MKV...) show their first frame. */
  async function posterFallback(path, box, unavailable) {
    try {
      const url = await invoke("poster", { path, maxWidth: THUMB_W });
      if (!App.file || App.file.path !== path) return;
      box.replaceChildren(el("img", { src: url, alt: "", draggable: "false" }));
    } catch (error) {
      App.log("WARNING", "Preview no disponible: " + WA.errorText(error));
      unavailable();
    }
  }

  async function details(file) {
    const info = file.info;
    const size = info ? info.size_bytes / 1048576 : (await invoke("file_sizes", { paths: [file.path] }))[0];
    const lines = [t("info_size", { mb: size })];
    if (info) {
      const dims = t("info_dims", { w: info.width, h: info.height });
      const fps = I18n.format("FPS: {fps:.1f}", { fps: info.fps });
      if (file.kind === "gif") {
        lines.push(dims, t("info_frames", { n: info.frames }), t("info_duration", { s: info.duration_s }), fps);
      } else if (file.kind === "video") {
        lines.push(dims, t("info_duration", { s: info.duration_s }), fps);
      } else {
        lines.push(dims);
      }
    }
    if (file.error) lines.push(t("info_unreadable", { err: file.error }));
    if (file.suggestion) lines.push(t("info_suggested", { preset: t("preset_" + file.suggestion) }));
    return lines.join("\n");
  }

  async function onFile(file) {
    const box = infoBox;
    const text = await details(file);
    if (box !== infoBox || App.file !== file) return;
    box.replaceChildren(
      preview(file),
      el("div.file-details", {},
        el("div.subheading", { text: file.name }),
        el("div.caption.secondary.details.selectable", { text })));
    refreshRecents();
  }

  App.steps[0] = { build, onFile };
})();
