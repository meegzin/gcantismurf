//! Steam Web API client (TASK-003). Transport is injected via `HttpGet`.

use std::collections::HashMap;

use super::json::{self, Value};
use super::model::{Bans, Lookup, OwnedGames, PlayerSummary, SteamError};

/// Steam accepts up to this many IDs in one GetPlayerBans call.
pub const BANS_BATCH_MAX: usize = 100;

pub const BASE_URL: &str = "https://api.steampowered.com";

#[derive(Debug, Clone, PartialEq)]
pub struct TransportError(pub String);

/// A raw HTTP response: status, headers (name, value) and body text.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    /// Case-insensitive header lookup, as HTTP header names are case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Minimal GET abstraction. Returns the full response, headers included.
pub trait HttpGet {
    fn get(&self, url: &str) -> Result<HttpResponse, TransportError>;
}

impl<T: HttpGet> HttpGet for &T {
    fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
        (**self).get(url)
    }
}

pub struct SteamClient<H: HttpGet> {
    http: H,
    key: String,
}

impl<H: HttpGet> SteamClient<H> {
    pub fn new(http: H, key: impl Into<String>) -> Self {
        SteamClient {
            http,
            key: key.into(),
        }
    }

    /// GetPlayerSummaries: only `timecreated` is read (account creation).
    pub fn player_summary(&self, steam_id: &str) -> Result<PlayerSummary, SteamError> {
        let v = self.call(
            "ISteamUser/GetPlayerSummaries/v2",
            &id_query("steamids", steam_id)?,
        )?;
        let p = first_player(v.get("response").and_then(|r| r.get("players")))?;
        Ok(PlayerSummary {
            created_at: num(p, "timecreated").map(|n| n as u64),
        })
    }

    /// GetPlayerBans: VAC and community bans.
    pub fn bans(&self, steam_id: &str) -> Result<Bans, SteamError> {
        let v = self.call(
            "ISteamUser/GetPlayerBans/v1",
            &id_query("steamids", steam_id)?,
        )?;
        let p = first_player(v.get("players"))?;
        Ok(bans_from(p))
    }

    /// GetPlayerBans for up to `BANS_BATCH_MAX` players in one call. The map holds the players
    /// Steam answered for; an ID Steam left out is absent from it.
    pub fn bans_batch(&self, steam_ids: &[String]) -> Result<HashMap<String, Bans>, SteamError> {
        if steam_ids.is_empty() || steam_ids.len() > BANS_BATCH_MAX {
            return Err(SteamError::Parse("batch size out of range"));
        }
        for id in steam_ids {
            id_query("steamids", id)?;
        }
        let query = format!("steamids={}", steam_ids.join(","));
        let v = self.call("ISteamUser/GetPlayerBans/v1", &query)?;
        let players = v
            .get("players")
            .and_then(Value::as_arr)
            .ok_or(SteamError::Parse("missing players"))?;
        Ok(players
            .iter()
            .filter_map(|p| {
                let id = p.get("SteamId").and_then(Value::as_str)?;
                Some((id.to_string(), bans_from(p)))
            })
            .collect())
    }

    /// GetOwnedGames. An empty list is how Steam reports a private profile,
    /// so it maps to `InsufficientData` rather than to an error or a zero.
    pub fn owned_games(&self, steam_id: &str) -> Result<Lookup<OwnedGames>, SteamError> {
        let query = format!(
            "{}&include_played_free_games=1",
            id_query("steamid", steam_id)?
        );
        let v = self.call("IPlayerService/GetOwnedGames/v1", &query)?;
        let resp = v
            .get("response")
            .ok_or(SteamError::Parse("missing response"))?;
        let games = match resp.get("games").and_then(Value::as_arr) {
            Some(g) if !g.is_empty() => g,
            _ => return Ok(Lookup::InsufficientData),
        };
        let cs2 = games.iter().find(|g| num(g, "appid") == Some(730.0));
        Ok(Lookup::Found(OwnedGames {
            game_count: num(resp, "game_count").map(|n| n as u32),
            cs2_playtime_minutes: cs2
                .and_then(|g| num(g, "playtime_forever"))
                .map(|n| n as u32),
        }))
    }

    /// Builds `{BASE}/{path}/?key=…&{query}`, sends it, and parses the body.
    fn call(&self, path: &str, query: &str) -> Result<Value, SteamError> {
        let url = format!("{BASE_URL}/{path}/?key={}&{query}", self.key);
        let resp = self.http.get(&url).map_err(|e| self.redact(e.0))?;
        match resp.status {
            200..=299 => json::parse(&resp.body).map_err(SteamError::Parse),
            403 => Err(SteamError::InvalidApiKey),
            429 => Err(SteamError::RateLimited {
                retry_after_secs: retry_after(&resp),
            }),
            other => Err(SteamError::Http(other)),
        }
    }

    fn redact(&self, msg: String) -> SteamError {
        let clean = if self.key.is_empty() {
            msg
        } else {
            msg.replace(&self.key, "[REDACTED]")
        };
        SteamError::Transport(clean)
    }
}

/// Wait time for a 429. The `Retry-After` header (delay in seconds) wins; a
/// `retry_after` field in the body is a fallback. HTTP-date values are not
/// parsed and yield `None`.
fn retry_after(resp: &HttpResponse) -> Option<u64> {
    if let Some(secs) = resp
        .header("retry-after")
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Some(secs);
    }
    json::parse(&resp.body)
        .ok()
        .as_ref()
        .and_then(|v| num(v, "retry_after"))
        .map(|n| n as u64)
}

fn id_query(name: &str, steam_id: &str) -> Result<String, SteamError> {
    if steam_id.is_empty() || !steam_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SteamError::InvalidSteamId);
    }
    Ok(format!("{name}={steam_id}"))
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

fn bans_from(p: &Value) -> Bans {
    Bans {
        vac_banned: p.get("VACBanned").and_then(Value::as_bool),
        community_banned: p.get("CommunityBanned").and_then(Value::as_bool),
        number_of_vac_bans: num(p, "NumberOfVACBans").map(|n| n as u32),
        number_of_game_bans: num(p, "NumberOfGameBans").map(|n| n as u32),
        days_since_last_ban: num(p, "DaysSinceLastBan").map(|n| n as u32),
    }
}

fn first_player(players: Option<&Value>) -> Result<&Value, SteamError> {
    players
        .and_then(Value::as_arr)
        .and_then(|a| a.first())
        .ok_or(SteamError::Parse("player not found"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const KEY: &str = "TESTKEY";
    const ID: &str = "76561190000000001";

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
    fn bans_url_carries_steamids_and_key_as_param() {
        let fake = Fake::new(200, r#"{"players":[{}]}"#);
        let client = SteamClient::new(&fake, KEY);
        client.bans(ID).unwrap();
        let urls = fake.seen.borrow();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].contains("steamids=7656119"));
        assert!(urls[0].contains("key=TESTKEY"));
        assert!(urls[0].contains("GetPlayerBans"));
    }

    #[test]
    fn bans_batch_sends_one_call_and_maps_each_player_by_steamid() {
        let body = r#"{"players":[
            {"SteamId":"76561190000000001","VACBanned":true,"CommunityBanned":false,"NumberOfVACBans":1,"DaysSinceLastBan":30},
            {"SteamId":"76561190000000002","VACBanned":false,"CommunityBanned":true}
        ]}"#;
        let fake = Fake::new(200, body);
        let ids = vec![
            "76561190000000001".to_string(),
            "76561190000000002".to_string(),
        ];
        let map = SteamClient::new(&fake, KEY).bans_batch(&ids).unwrap();
        let urls = fake.seen.borrow();
        assert_eq!(urls.len(), 1, "one call for the whole batch");
        assert!(urls[0].contains("steamids=76561190000000001,76561190000000002"));
        assert_eq!(map["76561190000000001"].vac_banned, Some(true));
        assert_eq!(map["76561190000000001"].days_since_last_ban, Some(30));
        assert_eq!(map["76561190000000002"].community_banned, Some(true));
    }

    #[test]
    fn bans_batch_leaves_out_ids_steam_did_not_answer() {
        let fake = Fake::new(200, r#"{"players":[{"SteamId":"76561190000000001"}]}"#);
        let ids = vec![
            "76561190000000001".to_string(),
            "76561190000000002".to_string(),
        ];
        let map = SteamClient::new(&fake, KEY).bans_batch(&ids).unwrap();
        assert!(map.contains_key("76561190000000001"));
        assert!(!map.contains_key("76561190000000002"));
    }

    #[test]
    fn bans_batch_rejects_empty_or_oversized_batches_before_any_request() {
        let fake = Fake::new(200, r#"{"players":[]}"#);
        assert!(SteamClient::new(&fake, KEY).bans_batch(&[]).is_err());
        let too_many: Vec<String> = (0..=BANS_BATCH_MAX)
            .map(|i| format!("7656119{i:08}"))
            .collect();
        assert!(SteamClient::new(&fake, KEY).bans_batch(&too_many).is_err());
        assert!(fake.seen.borrow().is_empty());
    }

    #[test]
    fn vac_active_maps_to_true() {
        let body = r#"{"players":[{"SteamId":"76561190000000001","CommunityBanned":false,"VACBanned":true,"NumberOfVACBans":1,"DaysSinceLastBan":12,"NumberOfGameBans":0,"EconomyBan":"none"}]}"#;
        let fake = Fake::new(200, body);
        let bans = SteamClient::new(&fake, KEY).bans(ID).unwrap();
        assert_eq!(bans.vac_banned, Some(true));
        assert_eq!(bans.number_of_vac_bans, Some(1));
        assert_eq!(bans.community_banned, Some(false));
    }

    #[test]
    fn private_profile_is_insufficient_data() {
        let fake = Fake::new(200, r#"{"response":{}}"#);
        let result = SteamClient::new(&fake, KEY).owned_games(ID);
        assert_eq!(result, Ok(Lookup::InsufficientData));
    }

    #[test]
    fn owned_games_reads_cs2_playtime() {
        let body = r#"{"response":{"game_count":2,"games":[{"appid":440,"playtime_forever":5},{"appid":730,"playtime_forever":600}]}}"#;
        let fake = Fake::new(200, body);
        let result = SteamClient::new(&fake, KEY).owned_games(ID);
        assert_eq!(
            result,
            Ok(Lookup::Found(OwnedGames {
                game_count: Some(2),
                cs2_playtime_minutes: Some(600),
            }))
        );
    }

    #[test]
    fn http_403_is_invalid_api_key_without_leaking_key() {
        let fake = Fake::new(403, "Forbidden");
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(err, SteamError::InvalidApiKey);
        assert!(!format!("{err:?}").contains(KEY));
    }

    #[test]
    fn http_429_reads_retry_after_header() {
        let fake = Fake::new(429, "").with_header("Retry-After", "30");
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(
            err,
            SteamError::RateLimited {
                retry_after_secs: Some(30)
            }
        );
    }

    #[test]
    fn http_429_header_name_is_case_insensitive() {
        let fake = Fake::new(429, "").with_header("retry-after", "7");
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(
            err,
            SteamError::RateLimited {
                retry_after_secs: Some(7)
            }
        );
    }

    #[test]
    fn http_429_header_wins_over_body_fallback() {
        let fake = Fake::new(429, r#"{"retry_after":99}"#).with_header("Retry-After", "30");
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(
            err,
            SteamError::RateLimited {
                retry_after_secs: Some(30)
            }
        );
    }

    #[test]
    fn http_429_falls_back_to_body_without_header() {
        let fake = Fake::new(429, r#"{"retry_after":30}"#);
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(
            err,
            SteamError::RateLimited {
                retry_after_secs: Some(30)
            }
        );
    }

    #[test]
    fn http_429_http_date_header_yields_none() {
        let fake = Fake::new(429, "").with_header("Retry-After", "Wed, 21 Oct 2026 07:28:00 GMT");
        let err = SteamClient::new(&fake, KEY).bans(ID).unwrap_err();
        assert_eq!(
            err,
            SteamError::RateLimited {
                retry_after_secs: None
            }
        );
    }

    #[test]
    fn missing_fields_become_none_without_panic() {
        let fake = Fake::new(200, r#"{"players":[{"SteamId":"76561190000000001"}]}"#);
        let bans = SteamClient::new(&fake, KEY).bans(ID).unwrap();
        assert_eq!(bans.vac_banned, None);
        assert_eq!(bans.number_of_vac_bans, None);

        let fake = Fake::new(200, r#"{"response":{"players":[{}]}}"#);
        let summary = SteamClient::new(&fake, KEY).player_summary(ID).unwrap();
        assert_eq!(summary.created_at, None);
    }

    #[test]
    fn transport_error_does_not_leak_key() {
        let err = SteamClient::new(Down, KEY).bans(ID).unwrap_err();
        assert!(matches!(err, SteamError::Transport(_)));
        assert!(!format!("{err:?}").contains(KEY));
    }

    #[test]
    fn invalid_steam_id_is_rejected_before_any_request() {
        let fake = Fake::new(200, "{}");
        let err = SteamClient::new(&fake, KEY).bans("7656119abc").unwrap_err();
        assert_eq!(err, SteamError::InvalidSteamId);
        assert!(fake.seen.borrow().is_empty());
    }
}
