// [gc-check] Content script for gamersclub.com.br/lobby. Reads the live DOM only.
// It runs in the GamersClub page, whose CSP blocks WebAssembly there, so it never loads WASM:
// player IDs are read here in JS, and the service worker (which has WASM) returns the view rows.
// The seals and the banner are drawn by overlay.js.

const DEBOUNCE_MS = 500;
const PLAYER_LINK_SELECTOR = 'a[href*="/jogador/"]';
const PLAYER_ID_RE = /\/jogador\/(\d+)/;

let debounceTimer = null;
let lastSent = null;
// View rows of the latest reply, kept so the seals can be redrawn if the GC page re-renders the rows.
let lastViews = null;
// Notice (banner text for a non-verdict problem) of the latest reply, redrawn with the seals.
let lastNotice = null;
let requestSeq = 0;

// Player ID -> first link to that player on the page. Anchors the seal next to the name.
function playerLinks() {
  const links = new Map();
  for (const a of document.querySelectorAll(PLAYER_LINK_SELECTOR)) {
    const m = PLAYER_ID_RE.exec(a.getAttribute("href") || "");
    if (m && !links.has(m[1])) links.set(m[1], a);
  }
  return links;
}

function anchorFor(id) {
  return playerLinks().get(id) ?? null;
}

// Draws the latest reply. Ignores replies that are no longer the latest.
// A reply with ok:false means the message itself failed: the notice says the check failed.
function applyReply(reply, seq) {
  if (seq !== requestSeq) return;
  if (!globalThis.GcOverlay) {
    console.error("[gc-check] overlay.js não carregado");
    return;
  }
  if (!reply || !reply.ok) {
    console.error("[gc-check] lobby sem resposta válida", reply && reply.error);
    lastNotice = (reply && reply.notice) || null;
    GcOverlay.render(lastViews ?? [], anchorFor, lastNotice);
    return;
  }
  lastViews = reply.views ?? [];
  lastNotice = reply.notice ?? null;
  GcOverlay.render(lastViews, anchorFor, lastNotice);
}

function extractAndSend() {
  const links = playerLinks();
  // Lenient: a lobby with no rooms is an empty list, not an error.
  const ids = [...links.keys()];
  if (links.size === 0) {
    console.info("[gc-check] lobby sem jogadores visíveis");
  }
  const key = ids.join(",");
  if (key === lastSent) {
    // Same list: nothing to ask the service worker, but redraw seals the page has removed.
    if (lastViews && globalThis.GcOverlay && !GcOverlay.isMounted(lastViews, anchorFor)) {
      GcOverlay.render(lastViews, anchorFor, lastNotice);
    }
    return;
  }
  lastSent = key;
  const seq = ++requestSeq;
  chrome.runtime
    .sendMessage({ type: "lobby_players", ids })
    .then((reply) => applyReply(reply, seq))
    .catch((err) => console.error("[gc-check] falha ao enviar jogadores da lobby", err));
}

function scheduleExtraction() {
  clearTimeout(debounceTimer);
  debounceTimer = setTimeout(extractAndSend, DEBOUNCE_MS);
}

// Rooms open and close by DOM changes, so re-run after mutations settle.
new MutationObserver(scheduleExtraction).observe(document.body, {
  childList: true,
  subtree: true,
});

extractAndSend();
