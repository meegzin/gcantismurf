// [gc-check] Options page glue (TASK-009). Format check and verdict mapping
// run in Rust/WASM; this file only moves values between the DOM, fetch and
// chrome.storage. It never logs: no console calls touch the key.
import init, { isValidSteamKeyFormat, steamKeyVerdict } from "./pkg/gc_check.js";

const STORAGE_KEY = "steam_api_key";
const CACHE_KEY = "gc_cache_v1";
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
