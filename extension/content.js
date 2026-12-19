// [gc-check] Content script for gamersclub.com.br/lobby. Reads the live DOM only.
// Extraction is the Rust function lobby_player_ids_json (src/lobby/extract.rs),
// loaded from the extension package. Visible player IDs go to the service worker.
// Requires pkg/ to be listed in web_accessible_resources (see the card's manifest keys).

const DEBOUNCE_MS = 500;
const PLAYER_LINK_SELECTOR = 'a[href*="/jogador/"]';

let wasmPromise = null;
let debounceTimer = null;
let lastSent = null;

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
      return; // same list as last time: nothing to tell the service worker
    }
    lastSent = key;
    chrome.runtime
      .sendMessage({ type: "lobby_players", players: ids.map((gc_id) => ({ gc_id })) })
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
