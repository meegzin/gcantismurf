// [gc-check] MV3 service worker. Holds no state in memory across idle periods:
// the service worker may be terminated by the browser at any time, so the WASM
// module is re-initialised on every wake-up.
import init, {
  ping,
  plan,
  plan_faceit_bans,
  evaluate,
  problemNoticeJson,
  overlay_view_json,
} from "./pkg/gc_check.js";

// Same key options.js writes. It is only read here, never logged.
const STORAGE_KEY = "steam_api_key";
// FACEIT key (TASK-014), written by options.js. Sent only as a Bearer header, never in a URL, never logged.
const FACEIT_KEY_STORAGE = "faceit_api_key";
// Steam URLs start with this (the planned URLs hold {KEY}, never the key). Used to tell Steam 403s apart.
const STEAM_URL_PREFIX = "https://api.steampowered.com/";
// FACEIT Data API base. Every URL under it gets the Bearer header; the FACEIT URLs hold no key.
const FACEIT_URL_PREFIX = "https://open.faceit.com/data/v4/";
// Persisted orchestrator cache text (Rust `Cache::save_to_string`). Never holds the key.
const CACHE_STORAGE_KEY = "gc_cache_v1";
// Line that separates verdict lines from the updated cache in `evaluate` output.
const CACHE_SEPARATOR = "---CACHE---";

// Pre-fetch bridge limits (see the wire format at the top of src/orchestrator.rs).
const KEY_PLACEHOLDER = "{KEY}";
const FETCH_CONCURRENCY = 2;
// Pause after each request, so a lobby of many rooms does not burst the APIs.
const PACE_MS = 150;
// Steam is paced harder: its limit is per IP and a lobby sends many calls at once.
const STEAM_PACE_MS = 1000;
// Stored epoch-seconds until which no network call is made after a 429 (chrome.storage.local).
const RATE_LIMIT_UNTIL_KEY = "gc_rate_limited_until";
// Used when a 429 has no usable Retry-After. Capped so one bad header cannot block for long.
const DEFAULT_COOLDOWN_S = 60;
const MAX_COOLDOWN_S = 900;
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

// Request headers for a planned URL: FACEIT URLs get the Bearer key, the rest none.
function headersFor(template, faceitKey) {
  return template.startsWith(FACEIT_URL_PREFIX) ? { Authorization: `Bearer ${faceitKey}` } : {};
}

// Fetches one planned URL. Retries 429, 5xx and network failures with capped
// exponential backoff. A 429 with a usable Retry-After is waited for, unless the
// wait is longer than MAX_RETRY_AFTER_S: then the 429 is returned as is.
// Errors are not inspected or logged: they may echo the URL, which holds the key.
async function fetchWithBackoff(template, key, faceitKey) {
  const url = template.split(KEY_PLACEHOLDER).join(key);
  const headers = headersFor(template, faceitKey);
  let last = { status: 0, retryAfter: "", body: "" };
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++) {
    let res = null;
    try {
      res = await fetch(url, { credentials: "omit", cache: "no-store", headers });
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
// `pass` is shared by every fetchAll of one lobby check. Once it is `skip`ped (a 429 was seen,
// or a cooldown is active), the remaining URLs are not sent: they come back with status 0.
async function fetchAll(urls, key, faceitKey, pass) {
  const results = new Array(urls.length);
  let next = 0;
  const worker = async () => {
    while (next < urls.length) {
      const i = next++;
      if (pass.skip) {
        results[i] = { status: 0, retryAfter: "", body: "" };
        continue;
      }
      results[i] = await fetchWithBackoff(urls[i], key, faceitKey);
      if (results[i].status === 429) {
        const secs = retryAfterSeconds(results[i].retryAfter.trim()) ?? DEFAULT_COOLDOWN_S;
        pass.skip = true;
        pass.limited = true;
        pass.retrySecs = Math.min(Math.max(pass.retrySecs, secs), MAX_COOLDOWN_S);
      }
      await sleep(urls[i].startsWith(STEAM_URL_PREFIX) ? STEAM_PACE_MS : PACE_MS);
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

// Notice (Rust `problem_notice_json`) for a problem code; null when there is nothing to show.
function noticeFor(code, retrySecs = 0) {
  return JSON.parse(problemNoticeJson(code, retrySecs));
}

// The state this pass ended in, read from response statuses only (never from bodies).
// Returns null when every player got a verdict or a cached one.
function problemFor(urls, fetched, results) {
  const steamRefused = fetched.some(
    (r, i) => urls[i].startsWith(STEAM_URL_PREFIX) && r.status === 403
  );
  if (steamRefused) return { code: "key_refused", retry: 0 };
  const limited = fetched.filter((r) => r.status === 429);
  if (limited.length > 0) {
    const waits = limited.map((r) => retryAfterSeconds(r.retryAfter.trim()) ?? 0);
    return { code: "rate_limited", retry: Math.max(...waits) };
  }
  if (results.some((r) => r.level === "error")) return { code: "unavailable", retry: 0 };
  return null;
}

// Banner notices for FACEIT (built here: Rust has no FACEIT problem code). Neither accuses anyone.
const FACEIT_NOT_CONFIGURED = {
  text: "Chave FACEIT não configurada: o sinal de ban na FACEIT não foi verificado.",
  actionLabel: "Configurar chave",
};
const FACEIT_REFUSED = {
  text: "A FACEIT recusou sua chave FACEIT. Confira a chave nas configurações.",
  actionLabel: "Configurar chave",
};

// Notice for the FACEIT signal only, read from response statuses (never bodies).
function faceitNoticeFor(faceitOn, urls, fetched) {
  if (!faceitOn) return FACEIT_NOT_CONFIGURED;
  const refused = fetched.some((r, i) => urls[i].startsWith(FACEIT_URL_PREFIX) && r.status === 403);
  return refused ? FACEIT_REFUSED : null;
}

const handlers = {
  async ping() {
    await ensureWasm();
    return { ok: true, response: ping() };
  },

  // Plan (Rust) -> fetch with backoff (JS) -> evaluate (Rust). Replies with ids and levels only,
  // plus `notice`: the banner message for a problem (null when there is none). Problems are
  // replies, not errors, so the lobby still shows what it can.
  // The cache is read from and written back to chrome.storage.local, so a repeat pass makes no requests for cached players.
  async lobby_players(message) {
    await ensureWasm();
    const ids = Array.isArray(message.ids) ? message.ids.map(String) : [];
    // An empty lobby is not a problem: no banner, whatever the key state.
    if (ids.length === 0) return { ok: true, results: [], notice: null };

    const stored = await chrome.storage.local.get([STORAGE_KEY, FACEIT_KEY_STORAGE, CACHE_STORAGE_KEY]);
    const key = stored[STORAGE_KEY];
    if (typeof key !== "string" || key === "") {
      return { ok: true, results: [], notice: noticeFor("no_key") };
    }
    const idsText = ids.join("\n");
    const cacheText =
      typeof stored[CACHE_STORAGE_KEY] === "string" ? stored[CACHE_STORAGE_KEY] : "";
    const now = Math.floor(Date.now() / 1000);

    // FACEIT is on only with its own key. Without it the signal is skipped (no accusation).
    const faceitKey = typeof stored[FACEIT_KEY_STORAGE] === "string" ? stored[FACEIT_KEY_STORAGE] : "";
    const faceitOn = faceitKey !== "";

    // Round 1: GC, Steam, and FACEIT lookups (cache misses only).
    // A 429 earlier in the cooldown window: no network calls now, cached verdicts still show.
    const coolingUntil = Number(stored[RATE_LIMIT_UNTIL_KEY]) || 0;
    const cooling = now < coolingUntil;
    const pass = {
      skip: cooling,
      limited: cooling,
      retrySecs: cooling ? coolingUntil - now : 0,
    };
    const planText = plan(idsText, cacheText, now, faceitOn);
    if (planText.startsWith("!ERR")) {
      console.warn("[gc-check] estado=check_failed etapa=plano");
      return { ok: true, results: [], notice: noticeFor("check_failed") };
    }
    const urls = planText.split("\n").filter((u) => u !== "");
    const fetched = await fetchAll(urls, key, faceitKey, pass);
    // Round 2 (FACEIT only): bans URLs need the player_id from round 1.
    let bansUrls = [];
    let bansFetched = [];
    if (faceitOn) {
      const bansText = plan_faceit_bans(idsText, cacheText, formatResponses(urls, fetched), now);
      if (bansText.startsWith("!ERR")) {
        console.warn("[gc-check] estado=check_failed etapa=faceit_plano");
        return { ok: true, results: [], notice: noticeFor("check_failed") };
      }
      bansUrls = bansText.split("\n").filter((u) => u !== "");
      bansFetched = await fetchAll(bansUrls, key, faceitKey, pass);
    }
    const allUrls = urls.concat(bansUrls);
    const allFetched = fetched.concat(bansFetched);
    const failed = allFetched.filter((r) => r.status !== 200).length;
    const responsesText = formatResponses(allUrls, allFetched);

    const evaluated = evaluate(idsText, cacheText, responsesText, now, key, faceitOn);
    const parts = evaluated.startsWith("!ERR") ? null : splitEvaluate(evaluated);
    if (parts === null) {
      console.warn("[gc-check] estado=check_failed etapa=avaliacao");
      return { ok: true, results: [], notice: noticeFor("check_failed") };
    }
    await chrome.storage.local.set({ [CACHE_STORAGE_KEY]: parts.cacheText });
    const results = parts.verdicts
      .split("\n")
      .filter((line) => line !== "")
      .map((line) => {
        const [id, level, reasons = ""] = line.split("\t");
        return { id, level, reasons };
      });
    if (pass.limited && !cooling) {
      await chrome.storage.local.set({ [RATE_LIMIT_UNTIL_KEY]: now + pass.retrySecs });
    }
    let problem = problemFor(allUrls, allFetched, results);
    // Always the capped wait (pass.retrySecs), not the raw Retry-After: a Steam wait of hours is shown as the cap.
    if (pass.limited && (problem === null || problem.code === "unavailable" || problem.code === "rate_limited")) {
      problem = { code: "rate_limited", retry: pass.retrySecs };
    }
    const faceitNotice = faceitNoticeFor(faceitOn, allUrls, allFetched);
    console.log(
      `[gc-check] lobby players=${ids.length} fetches=${allUrls.length} non-200=${failed} results=${results.length} faceit=${faceitOn ? "on" : "off"} faceit_fetches=${allUrls.filter((u) => u.startsWith(FACEIT_URL_PREFIX)).length}`
    );
    if (problem) console.warn(`[gc-check] estado=${problem.code} retry=${problem.retry}`);
    return {
      ok: true,
      results,
      notice: problem ? noticeFor(problem.code, problem.retry) : faceitNotice,
    };
  },

  // The content script cannot open the options page itself; the lobby banner asks for it.
  async open_options() {
    await chrome.runtime.openOptionsPage();
    return { ok: true };
  },
};

// The content script runs in the GamersClub page, whose CSP blocks WASM there. So the view rows
// (seal level, label and reason text) are computed here and sent back with every lobby reply.
async function withViews(reply) {
  if (!reply || !Array.isArray(reply.results)) return reply;
  const lines = (reply.results || [])
    .map((r) => `${r.id}\t${r.level}\t${r.reasons ?? ""}`)
    .join("\n");
  return { ...reply, views: JSON.parse(overlay_view_json(lines)) };
}

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const handler = message && typeof message.type === "string" ? handlers[message.type] : undefined;
  if (!handler) {
    sendResponse({ ok: false, error: "unknown message type" });
    return false;
  }
  handler(message)
    .then(withViews)
    .then(sendResponse)
    .catch((err) => {
      let notice = null;
      try {
        notice = noticeFor("check_failed");
      } catch (_) {
        notice = null;
      }
      sendResponse({ ok: false, error: String(err), notice, views: [] });
    });
  return true; // keep the channel open for the async reply
});
