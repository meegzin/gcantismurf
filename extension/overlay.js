// [gc-check] Lobby overlay (TASK-008). Classic script loaded before content.js; exposes GcOverlay.
// Text comes from the Rust view-model (ui::model) as JSON. Every string is set with textContent.
(function () {
  const PREFIX = "gcc";
  // Same wording as ui::model::BANNER_TEXT (Rust).
  const BANNER_TEXT = "Jogador suspeito — evite puxar partida contra ele";
  const TIP_TEXT = {
    warning: "Sinal de atenção: confira o perfil antes de decidir.",
    alert: "Vários sinais de suspeita. Evite puxar partida contra este jogador.",
    neutral: "Não há dados suficientes para uma avaliação.",
  };
  const GLYPH = { warning: "!", alert: "✕", neutral: "?" };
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
    const banner = document.getElementById(`${PREFIX}-banner`);
    if (banner) banner.remove();
  }

  function buildSeal(view) {
    const wrap = el("span", `${PREFIX}-wrap`);
    const seal = el("span", `${PREFIX}-seal ${PREFIX}-${view.code}`);
    seal.setAttribute("tabindex", "0");
    seal.setAttribute("role", "img");
    seal.setAttribute("aria-label", view.ariaLabel);
    seal.dataset.level = view.code;
    seal.appendChild(el("span", "", GLYPH[view.code] || "?")).setAttribute("aria-hidden", "true");
    seal.appendChild(el("span", "", view.label));
    if (reduceMotion.matches) seal.style.animation = "none";

    const tipId = `${PREFIX}-tip-${view.id}`;
    seal.setAttribute("aria-describedby", tipId);
    // The reasons (Rust view-model) when there are any; the generic line otherwise.
    const tip = el("span", `${PREFIX}-tip`, view.reasons || TIP_TEXT[view.code] || "");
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

  // Draws the seals next to each player's name and the alert banner. `views` comes from the
  // Rust view-model; `anchorFor(id)` returns the player's link element, or null.
  function render(views, anchorFor) {
    removeOverlay();
    let hasAlert = false;
    for (const view of views) {
      if (view.code === "none") continue;
      const anchor = anchorFor(view.id);
      if (!anchor) continue;
      anchor.insertAdjacentElement("afterend", buildSeal(view));
      if (view.banner) hasAlert = true;
    }
    showBanner(hasAlert);
  }

  // True when every drawn seal is still next to its link (the GC page may re-render rows).
  function isMounted(views, anchorFor) {
    return views.every((view) => {
      if (view.code === "none") return true;
      const anchor = anchorFor(view.id);
      return !anchor || (anchor.nextElementSibling && anchor.nextElementSibling.classList.contains(`${PREFIX}-wrap`));
    });
  }

  globalThis.GcOverlay = { render, isMounted };
})();
