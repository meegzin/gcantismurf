// [gc-check] MV3 service worker. Holds no state in memory across idle periods:
// the service worker may be terminated by the browser at any time, so the WASM
// module is re-initialised on every wake-up.
import init, { ping, plan, evaluate } from "./pkg/gc_check.js";

// Same key options.js writes. It is only read here, never logged.
const STORAGE_KEY = "steam_api_key";
// Persisted orchestrator cache text (Rust `Cache::save_to_string`). Never holds the key.
const CACHE_STORAGE_KEY = "gc_cache_v1";
// Line that separates verdict lines from the updated cache in `evaluate` output.
const CACHE_SEPARATOR = "---CACHE---";

// Pre-fetch bridge limits (see the wire format at the top of src/orchestrator.rs).
const KEY_PLACEHOLDER = "{KEY}";
const FETCH_CONCURRENCY = 4;
const MAX_ATTEMPTS = 3;
const BACKOFF_BASE_MS = 500;
const BACKOFF_CAP_MS = 8000;
// A Retry-After longer than this is not waited for: the 429 is returned and Rust pauses the client.
const MAX_RETRY_AFTER_S = 30;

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

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function backoffMs(attempt) {
  return Math.min(BACKOFF_BASE_MS * 2 ** (attempt - 1), BACKOFF_CAP_MS);
}

// Retry-After as delay-seconds only; HTTP-date values are treated as absent.
function retryAfterSeconds(value) {
  return /^\d+$/.test(value) ? Number(value) : null;
}

// Fetches one planned URL. Retries 429, 5xx and network failures with capped
// exponential backoff. A 429 with a usable Retry-After is waited for, unless the
// wait is longer than MAX_RETRY_AFTER_S: then the 429 is returned as is.
// Errors are not inspected or logged: they may echo the URL, which holds the key.
async function fetchWithBackoff(template, key) {
  const url = template.split(KEY_PLACEHOLDER).join(key);
  let last = { status: 0, retryAfter: "", body: "" };
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    let res = null;
    try {
      res = await fetch(url, { credentials: "omit", cache: "no-store" });
    } catch (_err) {
      res = null;
    }
    if (res === null) {
      last = { status: 0, retryAfter: "", body: "" };
      if (attempt < MAX_ATTEMPTS) await sleep(backoffMs(attempt));
      continue;
    }
    const retryAfter = res.headers.get("Retry-After") ?? "";
    const body = await res.text().catch(() => "");
    last = { status: res.status, retryAfter, body };
    const retriable = res.status === 429 || res.status >= 500;
    if (!retriable || attempt === MAX_ATTEMPTS) return last;
    let waitMs = backoffMs(attempt);
    if (res.status === 429) {
      const secs = retryAfterSeconds(retryAfter.trim());
      if (secs !== null) {
        if (secs > MAX_RETRY_AFTER_S) return last;
        waitMs = secs * 1000;
      }
    }
    await sleep(waitMs);
  }
  return last;
}

// Runs the planned fetches with at most FETCH_CONCURRENCY in flight.
async function fetchAll(urls, key) {
  const results = new Array(urls.length);
  let next = 0;
  const worker = async () => {
    while (next < urls.length) {
      const i = next++;
      results[i] = await fetchWithBackoff(urls[i], key);
    }
  };
  await Promise.all(Array.from({ length: Math.min(FETCH_CONCURRENCY, urls.length) }, worker));
  return results;
}

function escapeField(text) {
  return text.replace(/\\/g, "\\\\").replace(/\t/g, "\\t").replace(/\n/g, "\\n").replace(/\r/g, "\\r");
}

// Splits `evaluate` output into verdict text and the updated cache text.
function splitEvaluate(text) {
  const lines = text.split("\n");
  const at = lines.indexOf(CACHE_SEPARATOR);
  if (at === -1) return null;
  return { verdicts: lines.slice(0, at).join("\n"), cacheText: lines.slice(at + 1).join("\n") };
}

// One line per fetch: URL, status, Retry-After (or empty), escaped body.
function formatResponses(urls, results) {
  return urls
    .map((url, i) => {
      const r = results[i];
      const retry = r.retryAfter.replace(/[\t\r\n]/g, "");
      return `${url}\t${r.status}\t${retry}\t${escapeField(r.body)}\n`;
    })
    .join("");
}

const handlers = {
  async ping() {
    await ensureWasm();
    return { ok: true, response: ping() };
  },

  // Plan (Rust) -> fetch with backoff (JS) -> evaluate (Rust). Replies with ids and levels only.
  // The cache is read from and written back to chrome.storage.local, so a repeat pass makes no requests for cached players.
  async lobby_players(message) {
    await ensureWasm();
    const stored = await chrome.storage.local.get([STORAGE_KEY, CACHE_STORAGE_KEY]);
    const key = stored[STORAGE_KEY];
    if (typeof key !== "string" || key === "") {
      return { ok: false, error: "no API key stored" };
    }
    const ids = Array.isArray(message.ids) ? message.ids.map(String) : [];
    const idsText = ids.join("\n");
    const cacheText =
      typeof stored[CACHE_STORAGE_KEY] === "string" ? stored[CACHE_STORAGE_KEY] : "";
    const now = Math.floor(Date.now() / 1000);

    const planText = plan(idsText, cacheText, now);
    if (planText.startsWith("!ERR")) {
      return { ok: false, error: "plan failed" };
    }
    const urls = planText.split("\n").filter((u) => u !== "");
    const fetched = await fetchAll(urls, key);
    const failed = fetched.filter((r) => r.status !== 200).length;
    const responsesText = formatResponses(urls, fetched);

    const evaluated = evaluate(idsText, cacheText, responsesText, now, key);
    const parts = evaluated.startsWith("!ERR") ? null : splitEvaluate(evaluated);
    if (parts === null) {
      return { ok: false, error: "evaluate failed" };
    }
    await chrome.storage.local.set({ [CACHE_STORAGE_KEY]: parts.cacheText });
    const results = parts.verdicts
      .split("\n")
      .filter((line) => line !== "")
      .map((line) => {
        const [id, level, reasons = ""] = line.split("\t");
        return { id, level, reasons };
      });
    console.log(
      `[gc-check] lobby players=${ids.length} fetches=${urls.length} non-200=${failed} results=${results.length}`
    );
    return { ok: true, results };
  },
};

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const handler = message && typeof message.type === "string" ? handlers[message.type] : undefined;
  if (!handler) {
    sendResponse({ ok: false, error: "unknown message type" });
    return false;
  }
  handler(message)
    .then(sendResponse)
    .catch((err) => sendResponse({ ok: false, error: String(err) }));
  return true; // keep the channel open for the async reply
});
