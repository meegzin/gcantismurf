// [gc-check] Options page glue (TASK-009). Format check and verdict mapping
// run in Rust/WASM; this file only moves values between the DOM, fetch and
// chrome.storage. It never logs: no console calls touch the key.
import init, { isValidSteamKeyFormat, steamKeyVerdict } from "./pkg/gc_check.js";

const STORAGE_KEY = "steam_api_key";
const CACHE_KEY = "gc_cache_v1";
const FACEIT_KEY_STORAGE = "faceit_api_key";
// Synthetic SteamID64 used only for the live check; not a real account.
const TEST_STEAM_ID = "76561190000000001";

const MESSAGES = {
  valid: { state: "ok", text: "Chave válida. Salva com sucesso." },
  rejected: {
    state: "error",
    text: "A Steam recusou esta chave. Ela não foi salva; a chave anterior, se houver, continua.",
  },
  rate_limited: {
    state: "ok",
    text: "Chave salva. A Steam limitou as consultas agora, então ainda não foi possível confirmá-la.",
  },
  unexpected: {
    state: "ok",
    text: "Chave salva, mas não foi possível confirmá-la agora. Tente de novo mais tarde.",
  },
};

const form = document.getElementById("key-form");
const input = document.getElementById("api-key");
const toggle = document.getElementById("toggle-visibility");
const saveButton = document.getElementById("save");
const clearButton = document.getElementById("clear-cache");
const status = document.getElementById("status");
const faceitForm = document.getElementById("faceit-form");
const faceitInput = document.getElementById("faceit-key");
const faceitToggle = document.getElementById("toggle-faceit");
const faceitSave = document.getElementById("save-faceit");
const faceitClear = document.getElementById("clear-faceit");
const faceitStatus = document.getElementById("faceit-status");

let wasmReady = false;
const ready = init()
  .then(() => {
    wasmReady = true;
  })
  .catch(() => {
    wasmReady = false;
  });

function setStatus(text, state) {
  status.dataset.state = state;
  status.textContent = text;
}

function setBusy(busy) {
  saveButton.disabled = busy;
  clearButton.disabled = busy;
  form.setAttribute("aria-busy", String(busy));
}

// Sends the key to the Steam Web API with a synthetic SteamID and returns the
// verdict code from Rust. Network failures count as "unexpected".
async function checkWithSteam(key) {
  const url =
    "https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v2/" +
    `?key=${encodeURIComponent(key)}&steamids=${TEST_STEAM_ID}`;
  try {
    const res = await fetch(url, { cache: "no-store", credentials: "omit" });
    const body = await res.text();
    return steamKeyVerdict(res.status, body);
  } catch {
    return "unexpected";
  }
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  await ready;
  if (!wasmReady) {
    setStatus("Não foi possível carregar a validação. Recarregue a página.", "error");
    return;
  }

  const key = input.value.trim();
  if (!isValidSteamKeyFormat(key)) {
    input.setAttribute("aria-invalid", "true");
    setStatus("Formato inválido. A chave tem 32 caracteres hexadecimais (0–9 e a–f). Nada foi salvo.", "error");
    input.focus();
    return;
  }
  input.removeAttribute("aria-invalid");

  setBusy(true);
  setStatus("Verificando a chave na Steam…", "pending");
  try {
    const verdict = await checkWithSteam(key);
    const message = MESSAGES[verdict] ?? MESSAGES.unexpected;
    if (verdict !== "rejected") {
      await chrome.storage.local.set({ [STORAGE_KEY]: key });
    }
    setStatus(message.text, message.state);
  } catch {
    setStatus("Não foi possível salvar a chave. Tente de novo.", "error");
  } finally {
    setBusy(false);
  }
});

toggle.addEventListener("click", () => {
  const reveal = input.type === "password";
  input.type = reveal ? "text" : "password";
  toggle.setAttribute("aria-pressed", String(reveal));
  toggle.textContent = reveal ? "Ocultar chave" : "Mostrar chave";
});

clearButton.addEventListener("click", async () => {
  setBusy(true);
  try {
    await chrome.storage.local.remove(CACHE_KEY);
    setStatus("Cache limpo. Sua chave foi mantida.", "ok");
  } catch {
    setStatus("Não foi possível limpar o cache. Tente de novo.", "error");
  } finally {
    setBusy(false);
  }
});

// Shows that a key is already stored, without displaying it (field stays masked).
(async () => {
  try {
    const stored = await chrome.storage.local.get(STORAGE_KEY);
    if (typeof stored[STORAGE_KEY] === "string") {
      input.value = stored[STORAGE_KEY];
      setStatus("Já existe uma chave salva. Use Mostrar chave para conferi-la.", "ok");
    }
  } catch {
    // Storage unavailable: the page still works for a first save.
  }
})();

// FACEIT key (TASK-014). Only the format is checked here: no network call from this page.
// The key is never logged and never shown in a message.
const FACEIT_KEY_MIN = 16;
const FACEIT_KEY_MAX = 128;

function isPlausibleFaceitKey(key) {
  return key.length >= FACEIT_KEY_MIN && key.length <= FACEIT_KEY_MAX && !/\s/.test(key);
}

function setFaceitStatus(text, state) {
  faceitStatus.dataset.state = state;
  faceitStatus.textContent = text;
}

// A cached verdict made without FACEIT would hide a ban for up to the cache TTL, so saving
// or removing the key also clears the cache.
async function clearVerdictCache() {
  await chrome.storage.local.remove(CACHE_KEY);
}

faceitForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const key = faceitInput.value.trim();
  if (!isPlausibleFaceitKey(key)) {
    faceitInput.setAttribute("aria-invalid", "true");
    setFaceitStatus(
      `Formato inválido. A chave tem de ${FACEIT_KEY_MIN} a ${FACEIT_KEY_MAX} caracteres, sem espaços. Nada foi salvo.`,
      "error"
    );
    faceitInput.focus();
    return;
  }
  faceitInput.removeAttribute("aria-invalid");
  faceitSave.disabled = true;
  try {
    await chrome.storage.local.set({ [FACEIT_KEY_STORAGE]: key });
    await clearVerdictCache();
    setFaceitStatus("Chave FACEIT salva. Ela será usada nas próximas verificações.", "ok");
  } catch {
    setFaceitStatus("Não foi possível salvar a chave FACEIT. Tente de novo.", "error");
  } finally {
    faceitSave.disabled = false;
  }
});

faceitToggle.addEventListener("click", () => {
  const reveal = faceitInput.type === "password";
  faceitInput.type = reveal ? "text" : "password";
  faceitToggle.setAttribute("aria-pressed", String(reveal));
  faceitToggle.textContent = reveal ? "Ocultar chave" : "Mostrar chave";
});

faceitClear.addEventListener("click", async () => {
  faceitClear.disabled = true;
  try {
    await chrome.storage.local.remove(FACEIT_KEY_STORAGE);
    await clearVerdictCache();
    faceitInput.value = "";
    setFaceitStatus("Chave FACEIT removida. O sinal de ban na FACEIT ficou desligado.", "ok");
  } catch {
    setFaceitStatus("Não foi possível remover a chave FACEIT. Tente de novo.", "error");
  } finally {
    faceitClear.disabled = false;
  }
});

// Shows that a FACEIT key is stored, without displaying it (field stays masked).
(async () => {
  try {
    const stored = await chrome.storage.local.get(FACEIT_KEY_STORAGE);
    if (typeof stored[FACEIT_KEY_STORAGE] === "string") {
      faceitInput.value = stored[FACEIT_KEY_STORAGE];
      setFaceitStatus("Já existe uma chave FACEIT salva. Use Mostrar chave para conferi-la.", "ok");
    }
  } catch {
    // Storage unavailable: the page still works for a first save.
  }
})();
