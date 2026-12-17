// Upload Tool window (upload_tool.py). The user logs in to Steam in the
// application's own Steam window; the upload runs in the backend
// (uploader.rs) and reports back with upload-log, upload-progress and
// upload-done. Texts are the Python tool's, which was Spanish only.
(function () {
  "use strict";

  const { invoke, listen, el, errorText } = WA;
  const $ = (id) => document.getElementById(id);

  /** Upload mode → the text after the preset ("→ Artwork  /767/3/"). */
  const MODE_TEXT = { artwork: "Artwork  /767/3/", screenshot: "Screenshot  /767/5/", workshop: "Workshop  file_type=0" };
  /** How often the session banner is refreshed while there is no session. */
  const SESSION_POLL_MS = 4000;

  let presets = [];
  /** Listed files in order: {path, name, size_mb, input, row}. */
  const rows = [];
  let uploading = false;
  let hasSession = false;

  // ------------------------------------------------------------- presets
  /** _on_preset_change: mode label, Workshop appid and the spoof checkbox. */
  function onPresetChange() {
    const preset = presets.find((p) => p.key === $("preset").value) || presets[0];
    const workshop = preset.mode === "workshop";
    $("mode-label").textContent = `→ ${MODE_TEXT[preset.mode] || preset.mode}${preset.auto_spoof ? "  +spoof dims" : ""}`;
    $("workshop-appid").disabled = !workshop;
    $("appid-label").classList.toggle("disabled", !workshop);
    const spoof = $("spoof");
    if (preset.mode === "screenshot") {
      spoof.checked = false;
      spoof.disabled = true;
      $("spoof-text").textContent = "Spoof dims (auto en screenshot)";
    } else {
      spoof.disabled = false;
      $("spoof-text").textContent = "Spoof dims (1000×1) override";
    }
    $("spoof-box").classList.toggle("disabled", spoof.disabled);
  }

  function selectPreset(key) {
    if (!presets.some((p) => p.key === key)) return;
    $("preset").value = key;
    onPresetChange();
  }

  // ----------------------------------------------------------- file list
  /** _add_one: a checked row per new file (the backend drops missing ones). */
  function addRows(files) {
    for (const file of files) {
      const key = String(file.path).toLowerCase();
      if (rows.some((r) => String(r.path).toLowerCase() === key)) continue;
      const input = el("input", { type: "checkbox" });
      input.checked = true;
      const row = el("label.check", null, input, el("span", { text: `${file.name}  —  ${I18n.fixed(file.size_mb, 2)} MB` }));
      $("file-list").append(row);
      rows.push({ ...file, input, row });
    }
  }

  function removeRows(predicate) {
    for (let i = rows.length - 1; i >= 0; i--) {
      if (!predicate(rows[i])) continue;
      rows[i].row.remove();
      rows.splice(i, 1);
    }
  }

  async function addFiles() {
    const picked = await WA.pickFiles({
      title: "Seleccionar imágenes a subir",
      multiple: true,
      directory: false,
      filters: [
        { name: "Imágenes", extensions: ["gif", "jpg", "jpeg", "png", "bmp", "webp"] },
        { name: "GIF", extensions: ["gif"] },
        { name: "JPEG", extensions: ["jpg", "jpeg"] },
        { name: "PNG", extensions: ["png"] },
        { name: "Todos", extensions: ["*"] },
      ],
    });
    const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
    if (paths.length) addRows(await invoke("upload_files", { paths }));
  }

  async function addFolder() {
    const folder = await WA.pickFiles({ title: "Carpeta con imágenes", directory: true, multiple: false });
    if (!folder) return;
    try {
      addRows(await invoke("upload_folder_files", { folder }));
    } catch (error) {
      Dialogs.error("Carpeta con imágenes", errorText(error));
    }
  }

  /** The files and preset handed over by the main window or the command line. */
  async function takeInit() {
    const init = await invoke("upload_init");
    if (init.preset) selectPreset(init.preset);
    addRows(init.files);
  }

  // -------------------------------------------------------------- session
  async function refreshSession() {
    try {
      hasSession = await invoke("upload_check_session");
    } catch (_) {
      hasSession = false;
    }
    const banner = $("session-banner");
    banner.textContent = hasSession
      ? "Sesión de Steam iniciada en la ventana de Steam"
      : "Sin sesión de Steam: pulsa «Iniciar sesión en Steam» y entra con tu cuenta en esa ventana.";
    banner.className = "small session-banner " + (hasSession ? "ok" : "missing");
  }

  async function openSteam() {
    try {
      await invoke("upload_open_steam");
    } catch (error) {
      Dialogs.error("Steam", errorText(error));
    }
  }

  // --------------------------------------------------------------- upload
  function setUploading(on) {
    uploading = on;
    $("upload-btn").disabled = on;
    $("upload-btn").textContent = on ? "Subiendo…" : "🚀 Subir seleccionados a Steam";
  }

  function setProgress(fraction) {
    $("upload-progress").firstElementChild.style.width = Math.max(0, Math.min(1, fraction)) * 100 + "%";
  }

  function logLine(text) {
    const box = $("upload-log");
    box.append(text + "\n");
    box.scrollTop = box.scrollHeight;
  }

  /** _on_upload: checks, confirmation, then the backend uploads in the Steam window. */
  async function upload() {
    if (uploading) return;
    const selected = rows.filter((r) => r.input.checked).map((r) => r.path);
    if (!selected.length) {
      await Dialogs.warn("Nada marcado", "Marca al menos un archivo.");
      return;
    }
    await refreshSession();
    if (!hasSession) {
      await Dialogs.error("Sin sesión",
        "No hay sesión de Steam en la aplicación.\n\n"
        + "Pulsa «Iniciar sesión en Steam», entra con tu cuenta en esa ventana y vuelve a pulsar «Subir».");
      return;
    }
    const preset = presets.find((p) => p.key === $("preset").value) || presets[0];
    const appid = ($("workshop-appid").value || "480").trim();
    if (preset.mode === "workshop" && !/^[0-9]+$/.test(appid)) {
      await Dialogs.warn("appid no válido", "El appid de Workshop debe ser un número (480 por defecto).");
      return;
    }
    const ok = await Dialogs.ask("Confirmar",
      `Subir ${selected.length} archivos a Steam Workshop.\n\n`
      + "No cierres la ventana de Steam mientras se suben: cerrarla detiene la subida.\n\n¿Continuar?");
    if (!ok) return;
    setUploading(true);
    setProgress(0);
    try {
      await invoke("upload_start", {
        request: {
          files: selected,
          prefix: $("title-prefix").value,
          preset: $("preset").value,
          appid: $("workshop-appid").value,
          spoof: $("spoof").checked,
          existing_ids: $("pubids").value,
        },
      });
    } catch (error) {
      setUploading(false);
      Dialogs.error("Error", errorText(error));
    }
  }

  async function onDone({ summary }) {
    setUploading(false);
    setProgress(1);
    await Dialogs.info("Terminado", summary);
  }

  // ----------------------------------------------------------------- boot
  async function boot() {
    // Only the shared dialogs (Sí / No / Cancelar) are translated.
    await WA.bootWindow();

    presets = await invoke("upload_presets");
    $("preset").replaceChildren(...presets.map((p) => el("option", { value: p.key, text: p.label })));
    $("preset").addEventListener("change", onPresetChange);
    onPresetChange();

    $("steam-login").addEventListener("click", openSteam);
    $("add-files").addEventListener("click", addFiles);
    $("add-folder").addEventListener("click", addFolder);
    $("remove-checked").addEventListener("click", () => removeRows((r) => r.input.checked));
    $("clear-all").addEventListener("click", () => removeRows(() => true));
    $("upload-btn").addEventListener("click", upload);

    await listen("upload-log", logLine);
    await listen("upload-progress", setProgress);
    await listen("upload-done", onDone);
    await listen("upload-init", takeInit);
    await takeInit();

    await refreshSession();
    window.addEventListener("focus", refreshSession);
    setInterval(() => {
      if (!hasSession && !uploading) refreshSession();
    }, SESSION_POLL_MS);
  }

  boot();
})();
