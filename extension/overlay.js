// [gc-check] Lobby overlay (TASK-008). Classic script loaded before content.js; exposes GcOverlay.
// Text comes from the Rust view-model (ui::model) as JSON. Every string is set with textContent.
(function () {
  const PREFIX = "gcc";
  // Same wording as ui::model::BANNER_TEXT (Rust).
  const BANNER_TEXT = "Jogador suspeito — evite puxar partida contra ele";
  // Tooltips for the states without reasons. Neither "neutral" nor "unverified" is an accusation.
  const TIP_TEXT = {
    warning: "Sinal de atenção: confira o perfil antes de decidir.",
    alert: "Vários sinais de suspeita. Evite puxar partida contra este jogador.",
    neutral: "Dados insuficientes para avaliar este jogador (perfil privado ou jogos ocultos).",
    unverified: "Não foi possível verificar agora. Isto não é sinal de suspeita.",
  };
  const GLYPH = { warning: "!", alert: "✕", neutral: "?", unverified: "?" };
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

  // Closing the banner lasts until the page is reloaded (session only).
  let bannerDismissed = false;

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function removeOverlay() {
    document.querySelectorAll(`.${PREFIX}-wrap`).forEach((n) => n.remove());
    for (const id of [`${PREFIX}-banner`, `${PREFIX}-notice`]) {
      const node = document.getElementById(id);
      if (node) node.remove();
    }
  }

  // Only suspicion gets a seal. "neutral", "unverified" and "none" are drawn as nothing (the banner notice still explains problems).
  const SUSPICION_CODES = new Set(["warning", "alert"]);

  function buildSeal(view) {
    const wrap = el("span", `${PREFIX}-wrap`);
    const seal = el("span", `${PREFIX}-seal ${PREFIX}-${view.code}`);
    seal.setAttribute("tabindex", "0");
    seal.setAttribute("role", "img");
    seal.setAttribute("aria-label", view.ariaLabel);
    seal.dataset.level = view.code;
    seal.appendChild(el("span", "", GLYPH[view.code] || "?")).setAttribute("aria-hidden", "true");
    // Only the glyph and colour show on the row; the text (label and reasons) is in the hover tooltip.
    if (reduceMotion.matches) seal.style.animation = "none";

    const tipId = `${PREFIX}-tip-${view.id}`;
    seal.setAttribute("aria-describedby", tipId);
    // The reasons (Rust view-model) when there are any; the generic line otherwise.
    const detail = view.reasons || TIP_TEXT[view.code] || "";
    const tip = el("span", `${PREFIX}-tip`, view.label ? `${view.label}. ${detail}` : detail);
    tip.id = tipId;
    tip.setAttribute("role", "tooltip");

    wrap.appendChild(seal);
    wrap.appendChild(tip);
    return wrap;
  }

  function showBanner(hasAlert) {
    const existing = document.getElementById(`${PREFIX}-banner`);
    if (!hasAlert || bannerDismissed) {
      if (existing) existing.remove();
      return;
    }
    if (existing) return;
    const banner = el("div", `${PREFIX}-banner`, BANNER_TEXT);
    banner.id = `${PREFIX}-banner`;
    banner.setAttribute("role", "alert");
    const close = el("button", `${PREFIX}-banner-close`, "Fechar");
    close.type = "button";
    close.setAttribute("aria-label", "Fechar aviso de jogador suspeito");
    close.addEventListener("click", () => {
      bannerDismissed = true;
      banner.remove();
    });
    banner.appendChild(close);
    document.body.appendChild(banner);
  }

  // The notice for a problem that is not a verdict (no key, refused key, Steam down, rate limit).
  // Its text comes from Rust (`notice.text`). It sits at the bottom so it never covers the alert banner.
  function showNotice(notice) {
    const existing = document.getElementById(`${PREFIX}-notice`);
    if (existing) existing.remove();
    if (!notice) return;
    const box = el("div", `${PREFIX}-notice`, notice.text);
    box.id = `${PREFIX}-notice`;
    box.setAttribute("role", "status");
    if (notice.actionLabel) {
      const action = el("button", `${PREFIX}-notice-action`, notice.actionLabel);
      action.type = "button";
      action.addEventListener("click", () => {
        // Only the service worker can open the options page.
        chrome.runtime.sendMessage({ type: "open_options" }).catch(() => {});
      });
      box.appendChild(action);
    }
    document.body.appendChild(box);
  }

  // Draws the seals next to each player's name, the alert banner and the notice. `views` comes
  // from the Rust view-model; `anchorFor(id)` returns the player's link element, or null;
  // `notice` is the Rust notice for a problem (or null). An empty lobby draws nothing.
  function render(views, anchorFor, notice = null) {
    removeOverlay();
    let hasAlert = false;
    for (const view of views) {
      if (!SUSPICION_CODES.has(view.code)) continue;
      const anchor = anchorFor(view.id);
      if (!anchor) continue;
      // The seal floats over the player's cell (see overlay.css): it must not take up room in the GC grid.
      const host = anchor.parentElement;
      if (host && getComputedStyle(host).position === "static") host.style.position = "relative";
      anchor.insertAdjacentElement("afterend", buildSeal(view));
      if (view.banner) hasAlert = true;
    }
    showBanner(hasAlert);
    showNotice(notice);
  }

  // True when every drawn seal is still next to its link (the GC page may re-render rows).
  function isMounted(views, anchorFor) {
    return views.every((view) => {
      if (!SUSPICION_CODES.has(view.code)) return true;
      const anchor = anchorFor(view.id);
      return !anchor || (anchor.nextElementSibling && anchor.nextElementSibling.classList.contains(`${PREFIX}-wrap`));
    });
  }

  globalThis.GcOverlay = { render, isMounted };
})();
