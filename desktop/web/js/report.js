// Quality report window (quality_report.py show_quality_report_window).
// The report is computed in the engine; this page lays it out: header with
// the score, the visual comparison, the two metric charts (matplotlib in
// Python, a canvas here) and the recommendations. Texts are the Python
// window's, which was Spanish only.
(function () {
  "use strict";

  const { invoke, el, errorText } = WA;
  const $ = (id) => document.getElementById(id);
  /** Python's {:.Nf}: also "nan" / "inf" (JSON carries NaN and infinities as null). */
  const fixed = (value, digits) => {
    if (typeof value !== "number" || Number.isNaN(value)) return "nan";
    if (!Number.isFinite(value)) return value > 0 ? "inf" : "-inf";
    return I18n.fixed(value, digits);
  };
  const signed = (value, digits) => {
    const text = fixed(value, digits);
    return text.startsWith("-") ? text : "+" + text;
  };
  const num = (value, fallback = 0) => (typeof value === "number" ? value : value === undefined ? fallback : NaN);

  const RECOMMENDATION_ICONS = { success: "✅", warning: "⚠️", info: "ℹ️", danger: "❌" };

  let view = null;

  // --------------------------------------------------------------- header
  function fillHeader(report) {
    const score = num(report.overall_score, 50);
    const node = $("score");
    node.textContent = `${fixed(score, 1)}/100`;
    node.className = score > 70 ? "c-success" : score > 40 ? "c-warning" : "c-danger";
    $("generated").textContent = `Generado: ${report.timestamp}`;
  }

  // ------------------------------------------------------- visual compare
  /** _display_image_preview: first frame (300x200 at most) and file facts. */
  function fillPreview(node, path, thumb, info) {
    if (!thumb || !info) {
      node.replaceChildren(el("div.error.c-danger", { text: "Error cargando imagen" }));
      return;
    }
    let text = `${info.width}x${info.height} px\n${I18n.fixed(info.size_bytes / (1024 * 1024), 2)} MB`;
    if (WA.extension(path) === ".gif") {
      const durationMs = Math.round(info.duration_s * 1000);
      text += `\n${info.frames} frames @ ${I18n.fixed((info.frames * 1000) / Math.max(1, durationMs), 1)} FPS`;
    }
    node.replaceChildren(el("img", { src: thumb, alt: "" }), el("div.caption.muted", { text }));
  }

  /** _create_file_info_comparison: the eight rows of the Treeview. */
  function compareRows(report) {
    const o = report.original || {};
    const p = report.processed || {};
    const imp = report.improvements || {};
    const res = (m) => (m.resolution || [0, 0]).join("x");
    const pct = (key) => `${signed(num(imp[key]) * 100, 1)}%`;
    return [
      ["Resolución", res(o), res(p), `${fixed(num(imp.resolution_increase, 1), 2)}x`],
      ["Tamaño archivo", `${fixed(num(o.file_size_mb), 2)} MB`, `${fixed(num(p.file_size_mb), 2)} MB`, pct("file_size_change")],
      ["Nitidez", fixed(num(o.sharpness), 0), fixed(num(p.sharpness), 0), pct("sharpness_improvement")],
      ["Contraste", fixed(num(o.contrast), 1), fixed(num(p.contrast), 1), pct("contrast_improvement")],
      ["Saturación", fixed(num(o.saturation), 0), fixed(num(p.saturation), 0), pct("saturation_improvement")],
      ["Nivel de ruido", fixed(num(o.noise_level), 2), fixed(num(p.noise_level), 2), pct("noise_reduction")],
      ["Calidad general", `${fixed(num(o.quality_index) * 100, 1)}%`, `${fixed(num(p.quality_index) * 100, 1)}%`,
        pct("overall_quality_improvement")],
      ["SSIM", "—", "—", typeof imp.ssim === "number" ? fixed(imp.ssim, 4) : "N/A"],
    ];
  }

  function fillVisual() {
    const r = view.report;
    fillPreview($("preview-original"), r.original_file, view.original_thumb, view.original_info);
    fillPreview($("preview-processed"), r.processed_file, view.processed_thumb, view.processed_info);
    $("compare-rows").replaceChildren(...compareRows(r).map((row) => el("tr", null, ...row.map((cell) => el("td", { text: cell })))));
  }

  // --------------------------------------------------------------- charts
  /** The two charts of _create_metrics_charts, same values and colours. */
  function chartSpecs(report) {
    const o = report.original || {};
    const p = report.processed || {};
    const imp = report.improvements || {};
    const normalised = (m) => [num(m.sharpness) / 1000, num(m.contrast) / 128, num(m.saturation) / 255, num(m.edge_density) * 10];
    const gains = [
      (num(imp.resolution_increase, 1) - 1) * 100,
      num(imp.sharpness_improvement) * 100,
      num(imp.contrast_improvement) * 100,
      num(imp.saturation_improvement) * 100,
      num(imp.detail_enhancement) * 100,
    ];
    return {
      quality: {
        title: "Comparación de Calidad", xlabel: "Métricas", ylabel: "Valor normalizado",
        categories: ["Nitidez", "Contraste", "Saturación", "Detalle"],
        series: [
          { label: "Original", values: normalised(o), color: () => "--warning" },
          { label: "Procesado", values: normalised(p), color: () => "--success" },
        ],
        legend: true,
      },
      gains: {
        title: "Mejoras Porcentuales", xlabel: "Aspecto", ylabel: "Mejora (%)",
        categories: ["Resolución", "Nitidez", "Contraste", "Saturación", "Detalle"],
        series: [{ label: "", values: gains, color: (v) => (v > 0 ? "--success" : "--danger") }],
        zeroLine: true,
        rotate: true,
      },
    };
  }

  /** Round tick step (1, 2, 2.5, 5 x 10^k) for about five ticks over [lo, hi]. */
  function tickStep(lo, hi) {
    const raw = (hi - lo) / 5;
    const magnitude = 10 ** Math.floor(Math.log10(raw));
    return [1, 2, 2.5, 5, 10].map((m) => m * magnitude).find((s) => s >= raw * (1 - 1e-9));
  }

  function tickDecimals(step) {
    let digits = 0;
    while (digits < 8 && Math.abs(Math.round(step * 10 ** digits) - step * 10 ** digits) > 1e-6) digits++;
    return digits;
  }

  /** A bar chart with the look of the Python figure: title, axis labels, grid, legend. */
  function drawBars(canvas, spec) {
    const ratio = window.devicePixelRatio || 1;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (!width || !height) return;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    const g = canvas.getContext("2d");
    g.setTransform(ratio, 0, 0, ratio, 0, 0);

    const css = getComputedStyle(document.documentElement);
    const colour = (name) => css.getPropertyValue(name).trim();
    const scale = Number(css.getPropertyValue("--scale")) || 1;
    const font = (px, bold) => `${bold ? "600 " : ""}${Math.round(px * scale)}px ${css.getPropertyValue("--font")}`;
    const text = colour("--text");

    g.fillStyle = colour("--bg-primary");
    g.fillRect(0, 0, width, height);

    const values = spec.series.flatMap((s) => s.values).filter(Number.isFinite);
    let lo = Math.min(0, ...values);
    let hi = Math.max(0, ...values);
    if (lo === hi) hi = 1;
    const margin = (hi - lo) * 0.05;
    if (hi > 0) hi += margin;
    if (lo < 0) lo -= margin;
    const step = tickStep(lo, hi);
    const decimals = tickDecimals(step);
    const ticks = [];
    for (let v = Math.ceil(lo / step - 1e-9) * step; v <= hi + step * 1e-9; v += step) ticks.push(v);

    g.font = font(11);
    const tickWidth = Math.max(...ticks.map((v) => g.measureText(v.toFixed(decimals)).width));
    const left = 30 * scale + tickWidth + 10;
    const right = 12;
    const top = 32 * scale;
    const bottom = (spec.rotate ? 78 : 46) * scale;
    const plotW = width - left - right;
    const plotH = height - top - bottom;
    if (plotW < 40 || plotH < 40) return;
    const y = (v) => top + ((hi - v) / (hi - lo)) * plotH;
    const n = spec.categories.length;
    const slot = plotW / n;
    const x = (i) => left + slot * (i + 0.5);

    // Plot area, grid (alpha 0.3) and the y ticks.
    g.fillStyle = colour("--bg-secondary");
    g.fillRect(left, top, plotW, plotH);
    g.strokeStyle = "rgba(255, 255, 255, 0.3)";
    g.lineWidth = 1;
    g.fillStyle = text;
    g.textAlign = "right";
    g.textBaseline = "middle";
    for (const v of ticks) {
      const py = Math.round(y(v)) + 0.5;
      g.beginPath(); g.moveTo(left, py); g.lineTo(left + plotW, py); g.stroke();
      g.fillText(Object.is(Number(v.toFixed(decimals)), -0) ? (0).toFixed(decimals) : v.toFixed(decimals), left - 6, py);
    }
    for (let i = 0; i < n; i++) {
      const px = Math.round(x(i)) + 0.5;
      g.beginPath(); g.moveTo(px, top); g.lineTo(px, top + plotH); g.stroke();
    }

    // Bars: grouped at 0.35 of a slot each, or a single 0.8-wide bar.
    const barW = spec.series.length > 1 ? slot * 0.35 : slot * 0.8;
    g.globalAlpha = 0.8;
    spec.series.forEach((series, s) => {
      const offset = spec.series.length > 1 ? (s - (spec.series.length - 1) / 2) * barW : 0;
      series.values.forEach((v, i) => {
        if (!Number.isFinite(v)) return;
        g.fillStyle = colour(series.color(v));
        const y0 = y(Math.max(0, v));
        g.fillRect(x(i) + offset - barW / 2, y0, barW, Math.max(1, Math.abs(y(v) - y(0))));
      });
    });
    g.globalAlpha = 1;

    if (spec.zeroLine) {
      g.strokeStyle = "rgba(255, 255, 255, 0.5)";
      const py = Math.round(y(0)) + 0.5;
      g.beginPath(); g.moveTo(left, py); g.lineTo(left + plotW, py); g.stroke();
    }
    g.strokeStyle = colour("--border");
    g.strokeRect(left + 0.5, top + 0.5, plotW - 1, plotH - 1);

    // Category labels (rotated 45° and right-aligned like the Python chart).
    g.fillStyle = text;
    g.font = font(11);
    spec.categories.forEach((label, i) => {
      if (spec.rotate) {
        g.save();
        g.translate(x(i), top + plotH + 6);
        g.rotate(-Math.PI / 4);
        g.textAlign = "right";
        g.textBaseline = "middle";
        g.fillText(label, 0, 0);
        g.restore();
      } else {
        g.textAlign = "center";
        g.textBaseline = "top";
        g.fillText(label, x(i), top + plotH + 6);
      }
    });

    // Title and axis labels.
    g.textAlign = "center";
    g.textBaseline = "alphabetic";
    g.font = font(13, true);
    g.fillText(spec.title, left + plotW / 2, top - 10 * scale);
    g.font = font(12);
    g.fillText(spec.xlabel, left + plotW / 2, height - 8 * scale);
    g.save();
    g.translate(14 * scale, top + plotH / 2);
    g.rotate(-Math.PI / 2);
    g.textBaseline = "middle";
    g.fillText(spec.ylabel, 0, 0);
    g.restore();

    if (spec.legend) {
      g.font = font(11);
      const labels = spec.series.map((s) => s.label);
      const boxW = 34 + Math.max(...labels.map((l) => g.measureText(l).width));
      const lineH = 18 * scale;
      const bx = left + plotW - boxW - 8;
      const by = top + 8;
      g.fillStyle = "rgba(13, 17, 23, 0.8)";
      g.fillRect(bx, by, boxW, lineH * labels.length + 8);
      g.strokeStyle = colour("--border");
      g.strokeRect(bx + 0.5, by + 0.5, boxW - 1, lineH * labels.length + 7);
      g.textAlign = "left";
      g.textBaseline = "middle";
      spec.series.forEach((series, s) => {
        const ly = by + 4 + lineH * (s + 0.5);
        g.globalAlpha = 0.8;
        g.fillStyle = colour(series.color(1));
        g.fillRect(bx + 8, ly - 5, 16, 10);
        g.globalAlpha = 1;
        g.fillStyle = text;
        g.fillText(series.label, bx + 30, ly);
      });
    }
  }

  function installCharts() {
    const specs = chartSpecs(view.report);
    const pairs = [[$("chart-quality"), specs.quality], [$("chart-gains"), specs.gains]];
    // A hidden tab has no size: draw whenever a canvas gets (or changes) its size.
    const observer = new ResizeObserver(() => pairs.forEach(([canvas, spec]) => drawBars(canvas, spec)));
    pairs.forEach(([canvas]) => observer.observe(canvas));
  }

  // ------------------------------------------------------ recommendations
  function fillAdvice(report) {
    const list = report.recommendations || [];
    if (!list.length) {
      $("advice").replaceChildren(el("div.advice-none", { text: "✅ No hay recomendaciones específicas.\nEl procesamiento fue óptimo." }));
      return;
    }
    $("advice").replaceChildren(...list.map((rec) => el("fieldset.group", null,
      el("legend", { text: `💡 ${rec.title}` }),
      el("div.advice-message", { text: `${RECOMMENDATION_ICONS[rec.kind] || "💡"} ${rec.message}` }),
      rec.action ? el("div.advice-action", { text: `👉 ${rec.action}` }) : null)));
  }

  // ----------------------------------------------------------------- tabs
  function installTabs() {
    for (const tab of document.querySelectorAll(".tab")) {
      tab.addEventListener("click", () => {
        for (const other of document.querySelectorAll(".tab")) {
          const active = other === tab;
          other.classList.toggle("active", active);
          other.setAttribute("aria-selected", String(active));
          $("tab-" + other.dataset.tab).hidden = !active;
        }
      });
    }
  }

  // --------------------------------------------------------------- export
  async function exportReport() {
    if (!view) return;
    try {
      const path = await invoke("report_export", { id: view.id });
      await Dialogs.info("Quality Report", `Reporte guardado en:\n${path}`);
    } catch (error) {
      await Dialogs.error("Quality Report", `No se pudo exportar el reporte:\n${errorText(error)}`);
    }
  }

  async function boot() {
    await WA.bootWindow();
    installTabs();
    $("export").addEventListener("click", exportReport);
    $("close").addEventListener("click", () => WA.tauri.window.getCurrentWindow().close());
    try {
      const args = await invoke("window_args");
      const data = await invoke("report_get", { id: args.id });
      view = { ...data, id: args.id };
    } catch (error) {
      await Dialogs.error("Quality Report", errorText(error));
      return;
    }
    fillHeader(view.report);
    fillVisual();
    installCharts();
    fillAdvice(view.report);
  }

  boot();
})();
