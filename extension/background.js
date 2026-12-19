// [gc-check] MV3 service worker. Holds no state in memory across idle periods:
// the service worker may be terminated by the browser at any time.
//
// WASM loading is intentionally NOT wired yet. It needs wasm-bindgen, which
// is pending user approval. Until then, `ping` reports the gap instead of
// answering on the WASM's behalf.

// PENDING: wasm-bindgen approval. Replace `wasmExports` with the module
// loaded from the wasm-bindgen output (e.g. `await init()` from
// `pkg/gc_check.js`).
let wasmExports = null;

const handlers = {
  ping() {
    if (!wasmExports) {
      return { ok: false, error: "wasm not loaded (PENDING: wasm-bindgen approval)" };
    }
    return { ok: true, response: wasmExports.ping() };
  },
};

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const handler = message && typeof message.type === "string" ? handlers[message.type] : undefined;
  if (!handler) {
    sendResponse({ ok: false, error: "unknown message type" });
    return false;
  }
  sendResponse(handler());
  return false;
});
