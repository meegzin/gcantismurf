// [gc-check] Content script for gamersclub.com.br/lobby. Reads the live DOM only.
// Extraction is the Rust function lobby_player_ids_json (src/lobby/extract.rs),
// loaded from the extension package. Visible player IDs go to the service worker.
// The reply (ID + level) is turned into seals and the alert banner by overlay.js (TASK-008).
// Requires pkg/ to be listed in web_accessible_resources (see the card's manifest keys).

const DEBOUNCE_MS = 500;
const PLAYER_LINK_SELECTOR = 'a[href*="/jogador/"]';

let wasmPromise = null;
let debounceTimer = null;
let lastSent = null;
// View rows of the latest reply, kept so the seals can be redrawn if the GC page re-renders the rows.
let lastViews = null;
// Notice (banner text for a non-verdict problem) of the latest reply, redrawn with the seals.
let lastNotice = null;
let requestSeq = 0;

function loadWasm() {
  if (!wasmPromise) {
    wasmPromise = import(chrome.runtime.getURL("pkg/gc_check.js"))
      .then(async (mod) => {
        await mod.default();
        return mod;
      })
      .catch((err) => {
        wasmPromise = null; // retry on the next run
        throw err;
      });
  }
  return wasmPromise;
}

// Player ID -> first link to that player on the page. Anchors the seal next to the name.
function playerLinks() {
  const links = new Map();
  for (const a of document.querySelectorAll(PLAYER_LINK_SELECTOR)) {
    const m = /\/jogador\/(\d+)/.exec(a.getAttribute("href") || "");
    if (m && !links.has(m[1])) links.set(m[1], a);
  }
  return links;
}

function anchorFor(id) {
  return playerLinks().get(id) ?? null;
}

// Turns the service worker reply into view rows and draws them. Ignores replies that are no longer the latest.
// A reply with ok:false means the message itself failed (not a Steam state): the banner says the check failed.
async function applyReply(reply, seq) {
  if (seq !== requestSeq) return;
  if (!globalThis.GcOverlay) {
    console.error("[gc-check] overlay.js não carregado");
    return;
  }
  const wasm = await loadWasm();
  if (!reply || !reply.ok) {
    console.error("[gc-check] lobby sem resposta válida", reply && reply.error);
    lastNotice = JSON.parse(wasm.problemNoticeJson("check_failed", 0));
    GcOverlay.render(lastViews ?? [], anchorFor, lastNotice);
    return;
  }
  const lines = reply.results.map((r) => `${r.id}\t${r.level}\t${r.reasons ?? ""}`).join("\n");
  lastViews = JSON.parse(wasm.overlay_view_json(lines));
  lastNotice = reply.notice ?? null;
  GcOverlay.render(lastViews, anchorFor, lastNotice);
}

async function extractAndSend() {
  const linkCount = document.querySelectorAll(PLAYER_LINK_SELECTOR).length;
  try {
    const wasm = await loadWasm();
    // Lenient mode: a lobby with no rooms is an empty list, not an error.
    const ids = JSON.parse(wasm.lobby_player_ids_json(document.documentElement.outerHTML, false));
    if (linkCount === 0) {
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
  } catch (err) {
    console.error("[gc-check] falha na extração da lobby", err);
  }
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
