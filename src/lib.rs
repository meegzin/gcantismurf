#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

pub mod cache;
pub mod faceit;
pub mod lobby;
pub mod orchestrator;
pub mod profile;
pub mod rules;
pub mod steam;
pub mod ui;

/// Answers the extension's `ping` message. Exported to JS when built for wasm32.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn ping() -> String {
    "pong".to_string()
}

#[cfg(test)]
mod tests {
    use super::ping;

    #[test]
    fn ping_returns_pong() {
        assert_eq!(ping(), "pong");
    }
}
