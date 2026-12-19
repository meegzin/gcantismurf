//! Lobby player extraction (TASK-006). Pure Rust over HTML; the DOM is read in
//! `extension/content.js`.

pub mod extract;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// JS entry point. Returns a JSON array of player IDs, e.g. `["1000001"]`.
/// `strict = true` turns "no player links" into an error so the caller can log it.
/// IDs are digits only, so no JSON escaping is needed.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn lobby_player_ids_json(html: &str, strict: bool) -> Result<String, String> {
    let ids = if strict {
        extract::extract_player_ids_strict(html).map_err(|e| format!("{e:?}"))?
    } else {
        extract::extract_player_ids(html)
    };
    let quoted: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    Ok(format!("[{}]", quoted.join(",")))
}
