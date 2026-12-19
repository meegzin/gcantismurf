//! Steam API key checks for the options page (TASK-009). Pure: no I/O.
//! The page does the fetch and hands status + body to `verdict_from_response`.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

use super::json;

/// True when the key is exactly 32 hexadecimal characters (either case).
#[cfg_attr(target_arch = "wasm32", wasm_bindgen(js_name = isValidSteamKeyFormat))]
pub fn is_valid_key_format(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Valid,
    InvalidFormat,
    Rejected,
    RateLimited,
    Unexpected,
}

impl Verdict {
    /// Stable code the JS side switches on. Never contains the key.
    pub fn code(self) -> &'static str {
        match self {
            Verdict::Valid => "valid",
            Verdict::InvalidFormat => "invalid_format",
            Verdict::Rejected => "rejected",
            Verdict::RateLimited => "rate_limited",
            Verdict::Unexpected => "unexpected",
        }
    }
}

/// Maps a GetPlayerSummaries response to a verdict. A 200 whose body has a
/// `response` object means Steam accepted the key, even with no players.
pub fn verdict_from_response(status: u16, body: &str) -> Verdict {
    match status {
        200..=299 => match json::parse(body) {
            Ok(v) if v.get("response").is_some() => Verdict::Valid,
            _ => Verdict::Unexpected,
        },
        403 => Verdict::Rejected,
        429 => Verdict::RateLimited,
        _ => Verdict::Unexpected,
    }
}

/// JS entry point: the verdict code as a string (see `Verdict::code`).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = steamKeyVerdict)]
pub fn steam_key_verdict(status: u16, body: &str) -> String {
    verdict_from_response(status, body).code().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789ABCDEF0123456789abcdef";

    #[test]
    fn accepts_32_hex_chars_any_case() {
        assert!(is_valid_key_format(KEY));
        assert!(is_valid_key_format(&KEY.to_uppercase()));
    }

    #[test]
    fn rejects_wrong_length_empty_and_non_hex() {
        assert!(!is_valid_key_format(""));
        assert!(!is_valid_key_format(&KEY[..31]));
        assert!(!is_valid_key_format(&format!("{KEY}0")));
        assert!(!is_valid_key_format("g123456789abcdef0123456789abcdef"));
        assert!(!is_valid_key_format(" 0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn steam_200_with_response_object_is_valid() {
        let body = r#"{"response":{"players":[]}}"#;
        assert_eq!(verdict_from_response(200, body), Verdict::Valid);
    }

    #[test]
    fn steam_403_is_rejected() {
        assert_eq!(verdict_from_response(403, "Forbidden"), Verdict::Rejected);
    }

    #[test]
    fn steam_429_is_rate_limited() {
        assert_eq!(verdict_from_response(429, ""), Verdict::RateLimited);
    }

    #[test]
    fn other_status_or_bad_body_is_unexpected() {
        assert_eq!(verdict_from_response(500, ""), Verdict::Unexpected);
        assert_eq!(verdict_from_response(200, "<html>"), Verdict::Unexpected);
        assert_eq!(
            verdict_from_response(200, r#"{"other":1}"#),
            Verdict::Unexpected
        );
    }

    #[test]
    fn codes_are_stable_strings_for_js() {
        assert_eq!(Verdict::Valid.code(), "valid");
        assert_eq!(Verdict::InvalidFormat.code(), "invalid_format");
        assert_eq!(Verdict::Rejected.code(), "rejected");
        assert_eq!(Verdict::RateLimited.code(), "rate_limited");
        assert_eq!(Verdict::Unexpected.code(), "unexpected");
    }
}
