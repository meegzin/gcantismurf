//! Cliente da FACEIT Data API (TASK-014). Std only; transporte injetado via `HttpGet`.
//!
//! A chave FACEIT nunca entra em Rust: o JS a envia no cabeçalho `Authorization: Bearer`
//! de toda URL que começa com `BASE_URL`. Por isso as URLs daqui não carregam chave.

use crate::steam::json::{self, Value};
use crate::steam::{HttpGet, HttpResponse};

pub const BASE_URL: &str = "https://open.faceit.com/data/v4";

#[derive(Debug, Clone, PartialEq)]
pub enum FaceitError {
    InvalidSteamId,
    /// HTTP 403: a chave foi recusada.
    InvalidApiKey,
    RateLimited {
        retry_after_secs: Option<u64>,
    },
    Http(u16),
    Transport(String),
    Parse(&'static str),
}

/// Um ban registrado na FACEIT. Campos lidos com tolerância: ver a incerteza em `client.rs` (TASK-014).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceitBan {
    /// `reason`, ou `type` na falta dele. `None` quando a resposta não traz nenhum dos dois.
    pub ban_reason: Option<String>,
    /// Fim do ban (`banEnd`) em segundos Unix. `None` quando ausente ou não numérico.
    pub ends_at_secs: Option<u64>,
}

pub struct FaceitClient<H: HttpGet> {
    http: H,
}

impl<H: HttpGet> FaceitClient<H> {
    pub fn new(http: H) -> Self {
        FaceitClient { http }
    }

    /// `GET /players?game=cs2&game_player_id=<steamid64>`. `Ok(None)` quando o jogador não tem perfil FACEIT (404).
    pub fn lookup(&self, steam_id: &str) -> Result<Option<String>, FaceitError> {
        if steam_id.is_empty() || !steam_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(FaceitError::InvalidSteamId);
        }
        let url = format!("{BASE_URL}/players?game=cs2&game_player_id={steam_id}");
        let Some(body) = self.get(&url)? else {
            return Ok(None);
        };
        body.get("player_id")
            .and_then(Value::as_str)
            .map(|id| Some(id.to_string()))
            .ok_or(FaceitError::Parse("missing player_id"))
    }

    /// `GET /players/{player_id}/bans`. Lista vazia quando não há bans ou o jogador não existe (404).
    pub fn bans(&self, player_id: &str) -> Result<Vec<FaceitBan>, FaceitError> {
        // The ID goes into the path: only ASCII letters, digits and '-' are allowed.
        let safe = !player_id.is_empty()
            && player_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !safe {
            return Err(FaceitError::Parse("invalid player_id"));
        }
        let url = format!("{BASE_URL}/players/{player_id}/bans");
        let Some(body) = self.get(&url)? else {
            return Ok(Vec::new());
        };
        let items = body
            .get("items")
            .and_then(Value::as_arr)
            .ok_or(FaceitError::Parse("missing items"))?;
        Ok(items.iter().map(parse_ban).collect())
    }

    /// GET and status mapping. 404 is `Ok(None)`: a missing player is not an error.
    fn get(&self, url: &str) -> Result<Option<Value>, FaceitError> {
        let resp = self
            .http
            .get(url)
            .map_err(|e| FaceitError::Transport(e.0))?;
        match resp.status {
            200..=299 => json::parse(&resp.body)
                .map(Some)
                .map_err(FaceitError::Parse),
            404 => Ok(None),
            403 => Err(FaceitError::InvalidApiKey),
            429 => Err(FaceitError::RateLimited {
                retry_after_secs: retry_after(&resp),
            }),
            other => Err(FaceitError::Http(other)),
        }
    }
}

/// Reads one ban. Unknown or missing fields become `None`; nothing panics.
fn parse_ban(v: &Value) -> FaceitBan {
    let text = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    FaceitBan {
        ban_reason: text("reason").or_else(|| text("type")),
        ends_at_secs: v
            .get("banEnd")
            .and_then(Value::as_f64)
            .filter(|n| *n >= 0.0)
            .map(|n| n as u64),
    }
}

/// `Retry-After` in seconds (header first, then a `retry_after` body field), as in the Steam client.
fn retry_after(resp: &HttpResponse) -> Option<u64> {
    if let Some(secs) = resp
        .header("retry-after")
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Some(secs);
    }
    json::parse(&resp.body)
        .ok()
        .and_then(|v| v.get("retry_after").and_then(Value::as_f64))
        .map(|n| n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::{HttpResponse, TransportError};
    use std::cell::RefCell;

    const STEAM_ID: &str = "76561190000000001";
    const PLAYER: &str = "7f3c2a1e-0000-4000-8000-000000000001";

    struct Fake {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
        seen: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(status: u16, body: &str) -> Self {
            Fake {
                status,
                headers: vec![],
                body: body.to_string(),
                seen: RefCell::new(vec![]),
            }
        }
        fn with_header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_string(), value.to_string()));
            self
        }
    }

    impl HttpGet for Fake {
        fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
            self.seen.borrow_mut().push(url.to_string());
            Ok(HttpResponse {
                status: self.status,
                headers: self.headers.clone(),
                body: self.body.clone(),
            })
        }
    }

    struct Down;

    impl HttpGet for Down {
        fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
            Err(TransportError(format!("connect failed for {url}")))
        }
    }

    #[test]
    fn lookup_url_carries_game_and_steamid64() {
        let fake = Fake::new(200, r#"{"player_id":"x"}"#);
        FaceitClient::new(&fake).lookup(STEAM_ID).unwrap();
        let urls = fake.seen.borrow();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].contains("game=cs2"));
        assert!(urls[0].contains("game_player_id=76561190000000001"));
        assert!(urls[0].starts_with("https://open.faceit.com/data/v4/players?"));
        assert!(!urls[0].contains("key="));
    }

    #[test]
    fn lookup_returns_player_id() {
        let body = format!(r#"{{"player_id":"{PLAYER}","nickname":"x"}}"#);
        let fake = Fake::new(200, &body);
        let id = FaceitClient::new(&fake).lookup(STEAM_ID).unwrap();
        assert_eq!(id, Some(PLAYER.to_string()));
    }

    #[test]
    fn lookup_404_is_no_profile_not_error() {
        let fake = Fake::new(404, r#"{"errors":[]}"#);
        assert_eq!(FaceitClient::new(&fake).lookup(STEAM_ID), Ok(None));
    }

    #[test]
    fn lookup_without_player_id_is_parse_error() {
        let fake = Fake::new(200, r#"{"nickname":"x"}"#);
        assert_eq!(
            FaceitClient::new(&fake).lookup(STEAM_ID),
            Err(FaceitError::Parse("missing player_id"))
        );
    }

    #[test]
    fn bans_url_uses_player_id_from_lookup() {
        let fake = Fake::new(200, r#"{"start":0,"end":0,"items":[]}"#);
        FaceitClient::new(&fake).bans(PLAYER).unwrap();
        assert_eq!(
            fake.seen.borrow()[0],
            format!("https://open.faceit.com/data/v4/players/{PLAYER}/bans")
        );
    }

    #[test]
    fn ban_reads_reason_and_end_time() {
        let body = r#"{"start":0,"end":1,"items":[{"reason":"Cheating","banEnd":1800000000}]}"#;
        let fake = Fake::new(200, body);
        let bans = FaceitClient::new(&fake).bans(PLAYER).unwrap();
        assert_eq!(
            bans,
            vec![FaceitBan {
                ban_reason: Some("Cheating".into()),
                ends_at_secs: Some(1_800_000_000),
            }]
        );
    }

    #[test]
    fn ban_without_reason_falls_back_to_type() {
        let fake = Fake::new(
            200,
            r#"{"items":[{"type":"MATCH_BAN","banEnd":"2026-01-01"}]}"#,
        );
        let bans = FaceitClient::new(&fake).bans(PLAYER).unwrap();
        assert_eq!(bans[0].ban_reason, Some("MATCH_BAN".into()));
        assert_eq!(bans[0].ends_at_secs, None);
    }

    #[test]
    fn empty_items_means_no_bans() {
        let fake = Fake::new(200, r#"{"start":0,"end":0,"items":[]}"#);
        assert_eq!(FaceitClient::new(&fake).bans(PLAYER), Ok(vec![]));
    }

    #[test]
    fn bans_404_means_no_bans() {
        let fake = Fake::new(404, "");
        assert_eq!(FaceitClient::new(&fake).bans(PLAYER), Ok(vec![]));
    }

    #[test]
    fn http_403_is_invalid_api_key() {
        let fake = Fake::new(403, "Forbidden");
        assert_eq!(
            FaceitClient::new(&fake).lookup(STEAM_ID),
            Err(FaceitError::InvalidApiKey)
        );
    }

    #[test]
    fn http_429_reads_retry_after() {
        let fake = Fake::new(429, "").with_header("Retry-After", "30");
        assert_eq!(
            FaceitClient::new(&fake).bans(PLAYER),
            Err(FaceitError::RateLimited {
                retry_after_secs: Some(30)
            })
        );
    }

    #[test]
    fn transport_error_is_returned_as_transport() {
        let err = FaceitClient::new(Down).lookup(STEAM_ID).unwrap_err();
        assert!(matches!(err, FaceitError::Transport(_)));
    }

    #[test]
    fn invalid_steam_id_is_rejected_before_any_request() {
        let fake = Fake::new(200, "{}");
        let err = FaceitClient::new(&fake).lookup("7656119abc").unwrap_err();
        assert_eq!(err, FaceitError::InvalidSteamId);
        assert!(fake.seen.borrow().is_empty());
    }

    #[test]
    fn player_id_with_path_characters_is_rejected_before_any_request() {
        let fake = Fake::new(200, r#"{"items":[]}"#);
        assert!(FaceitClient::new(&fake).bans("abc/../x").is_err());
        assert!(fake.seen.borrow().is_empty());
    }
}
