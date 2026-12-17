// In-page dialogs: the message boxes of the Python build (showinfo,
// showwarning, showerror, askyesno, askfloat) and the frame of the custom
// dialogs. They are modal inside the window, close with Escape and take their
// button texts from the translations.
(function (global) {
  "use strict";

  const { el, t } = global.WA;
  const stack = [];

  /**
   * Open a modal. `build(body, close)` fills the body; `buttons` go in the
   * footer, and a button's `onClick(close, button)` replaces closing with its
   * `value`. Resolves with the value passed to close() (undefined on Escape).
   */
  function modal({ title, width, height, build, buttons, footStart, onEscape, closable = true }) {
    return new Promise((resolve) => {
      const previousFocus = document.activeElement;
      const body = el("div.modal-body");
      const foot = el("div.modal-foot");
      const box = el("div.modal", { role: "dialog", "aria-modal": "true", "aria-label": title });
      box.style.width = width ? width + "px" : "";
      if (height) box.style.height = height + "px";
      const head = el("div.modal-head", null, el("span", { text: title }));
      const backdrop = el("div.modal-backdrop", null, box);
      let done = false;

      function close(value) {
        if (done) return;
        done = true;
        backdrop.remove();
        stack.splice(stack.indexOf(entry), 1);
        if (previousFocus && previousFocus.focus) previousFocus.focus();
        resolve(value);
      }
      const entry = { close, escape: () => (onEscape ? onEscape(close) : close(undefined)), closable };

      if (closable) {
        head.append(el("button.close", { "aria-label": t("close_btn"), text: "✕", onclick: () => entry.escape() }));
      }
      box.append(head, body);
      if (build) build(body, close);
      if (buttons && buttons.length) {
        if (footStart) foot.append(footStart);
        for (const spec of buttons) {
          foot.append(el("button.btn" + (spec.cls ? "." + spec.cls.split(" ").join(".") : ""), {
            text: spec.text,
            onclick: (e) => (spec.onClick ? spec.onClick(close, e.currentTarget) : close(spec.value)),
          }));
        }
        box.append(foot);
      }
      stack.push(entry);
      document.body.append(backdrop);
      const focusable = box.querySelector("[autofocus]") || foot.querySelector(".btn.accent") || foot.querySelector(".btn");
      if (focusable) focusable.focus();
    });
  }

  document.addEventListener("keydown", (e) => {
    const top = stack[stack.length - 1];
    if (!top) return;
    if (e.key === "Escape" && top.closable) {
      e.preventDefault();
      e.stopPropagation();
      top.escape();
    }
  }, true);

  /** True while a modal is open: the window's shortcuts stay quiet. */
  function isOpen() {
    return stack.length > 0;
  }

  const ICONS = { info: "ℹ", warning: "⚠", error: "⛔", question: "?" };

  function message(kind, title, text) {
    return modal({
      title,
      width: 440,
      build: (body) => body.append(el("div.message." + kind, null,
        el("div.icon", { text: ICONS[kind] }), el("div.text", { text }))),
      buttons: [{ text: "OK", cls: "accent", value: true }],
    });
  }

  const info = (title, text) => message("info", title, text);
  const warn = (title, text) => message("warning", title, text);
  const error = (title, text) => message("error", title, text);

  /** Yes / No question: resolves true or false. */
  function ask(title, text) {
    return modal({
      title,
      width: 460,
      build: (body) => body.append(el("div.message.question", null,
        el("div.icon", { text: ICONS.question }), el("div.text", { text }))),
      buttons: [
        { text: t("no"), cls: "outline", value: false },
        { text: t("yes"), cls: "accent", value: true },
      ],
      onEscape: (close) => close(false),
    }).then((value) => value === true);
  }

  /** Number question (tkinter askfloat): resolves the value or null. */
  function askFloat(title, text, { initial, min, max }) {
    let input;
    let hint;
    const accept = (close) => {
      const value = Number(String(input.value).replace(",", "."));
      if (!Number.isFinite(value) || value < min || value > max) {
        hint.textContent = `${min} – ${max}`;
        input.focus();
        return;
      }
      close(value);
    };
    return modal({
      title,
      width: 380,
      build: (body, close) => {
        input = el("input", { type: "text", value: String(initial), autofocus: true, style: { width: "100%" } });
        input.addEventListener("keydown", (e) => {
          if (e.key === "Enter") accept(close);
        });
        hint = el("div.caption.c-danger", { style: { minHeight: "14px", marginTop: "4px" } });
        body.append(el("div.text.pre", { text, style: { marginBottom: "10px" } }), input, hint);
        setTimeout(() => input.select(), 0);
      },
      buttons: [
        { text: t("cancel_btn"), cls: "outline", value: null },
        { text: "OK", cls: "accent", onClick: accept },
      ],
      onEscape: (close) => close(null),
    }).then((value) => (value === undefined ? null : value));
  }

  global.Dialogs = { modal, info, warn, error, ask, askFloat, isOpen };
})(window);
