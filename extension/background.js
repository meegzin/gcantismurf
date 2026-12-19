// [gc-check] MV3 service worker. Holds no state in memory across idle periods:
// the service worker may be terminated by the browser at any time, so the WASM
// module is re-initialised on every wake-up.
import init, { ping } from "./pkg/gc_check.js";

let ready = null;

function ensureWasm() {
  if (!ready) {
    ready = init().catch((err) => {
      ready = null;
      throw err;
    });
  }
  return ready;
}

const handlers = {
  async ping() {
    await ensureWasm();
    return { ok: true, response: ping() };
  },
};

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const handler = message && typeof message.type === "string" ? handlers[message.type] : undefined;
  if (!handler) {
    sendResponse({ ok: false, error: "unknown message type" });
    return false;
  }
  handler()
    .then(sendResponse)
    .catch((err) => sendResponse({ ok: false, error: String(err) }));
  return true; // keep the channel open for the async reply
});
