//! Lobby check orchestrator (TASK-007). Pure Rust, std only, no real network.
//!
//! For each player ID: check the cache, then fetch the GC profile and the
//! Steam facts (bans, owned games), evaluate the rules and return one result
//! per player. Transport (`HttpGet`) and clock (`Clock`) are injected.
//!
//! Concurrency is a *logical* limit: players are processed in sequential
//! waves of at most `Config::concurrency` items. WASM is single-threaded, so
//! nothing is actually in flight at the same time. A 429 pauses the whole
//! client (not one player) until the returned `retry_after` has passed.
//! Only the key is a parameter and it is never stored in the cache, an error
//! or a returned value.

use crate::cache::{Cache, Clock};
use crate::profile::{parse_profile, GcProfile};
use crate::rules::{evaluate, Level, RulesConfig, SteamFacts, Verdict};
use crate::steam::{HttpGet, Lookup, SteamClient, SteamError};

/// GC public profile URL prefix; the player ID is appended.
pub const GC_PROFILE_BASE: &str = "https://gamersclub.com.br/jogador/";

/// Tunables. `concurrency` is a logical limit per wave (see module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Max players per sequential wave. Card's provisional value: 4.
    pub concurrency: usize,
    /// Cache TTL in seconds for per-player outcomes. TBD.
    pub cache_ttl_secs: u64,
    /// Pause used when a 429 carries no usable `Retry-After`. TBD.
    pub default_pause_secs: u64,
    pub rules: RulesConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            concurrency: 4,
            cache_ttl_secs: 3600,
            default_pause_secs: 60,
            rules: RulesConfig::default(),
        }
    }
}

/// Error markers. A player's failure never carries the key or raw bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Network, HTTP 5xx/other, parse failure, invalid ID, or skipped during a pause.
    Unavailable,
    /// The source answered 429 for this player.
    RateLimited,
    /// Steam answered 403 (key rejected).
    InvalidKey,
    /// The GC page did not match the known layout.
    ProfileUnrecognized,
}

/// What one player ended with.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Verdict(Verdict),
    /// Steam games are private and nothing else raised a signal, so "clean" cannot be claimed.
    Insufficient,
    Error(ErrorKind),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerResult {
    pub id: String,
    pub outcome: Outcome,
}

impl PlayerResult {
    /// Level for the overlay, `None` when there is no verdict.
    pub fn level(&self) -> Option<Level> {
        match &self.outcome {
            Outcome::Verdict(v) => Some(v.level),
            _ => None,
        }
    }
}

/// Plain counters for the `[gc-check]` console log. No secrets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PassStats {
    pub players: usize,
    pub hits: usize,
    pub misses: usize,
    pub errors_unavailable: usize,
    pub errors_rate_limited: usize,
    pub errors_invalid_key: usize,
    pub errors_profile: usize,
    pub waves: usize,
    pub max_wave_size: usize,
    /// Length of the pause started during this pass, if any.
    pub paused_for_secs: Option<u64>,
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pass {
    /// Exactly one entry per input ID, in input order.
    pub results: Vec<PlayerResult>,
    pub stats: PassStats,
}

/// Runs checks over an injected transport. Deliberately has no `Debug` impl: it holds the key.
pub struct Orchestrator<H: HttpGet, C: Clock + Clone> {
    http: H,
    key: String,
    config: Config,
    clock: C,
    cache: Cache<Outcome, C>,
    /// Instant (unix seconds) until which the whole client is paused.
    paused_until: Option<u64>,
    /// Pause length recorded during the current pass.
    last_pause: Option<u64>,
}

impl<H: HttpGet, C: Clock + Clone> Orchestrator<H, C> {
    pub fn new(http: H, key: impl Into<String>, config: Config, clock: C) -> Self {
        let cache = Cache::new(config.cache_ttl_secs, clock.clone());
        Self { http, key: key.into(), config, clock, cache, paused_until: None, last_pause: None }
    }

    /// Checks every ID and returns one result per ID, in input order.
    /// Sequential waves of at most `concurrency` players; a failure never stops the pass.
    pub fn run_pass(&mut self, ids: &[String]) -> Pass {
        let start = self.clock.now_secs();
        self.last_pause = None;
        let mut stats = PassStats { players: ids.len(), ..Default::default() };
        let mut results = Vec::with_capacity(ids.len());
        for wave in ids.chunks(self.config.concurrency.max(1)) {
            stats.waves += 1;
            stats.max_wave_size = stats.max_wave_size.max(wave.len());
            for id in wave {
                let outcome = self.check_player(id, &mut stats);
                count_error(&outcome, &mut stats);
                results.push(PlayerResult { id: id.clone(), outcome });
            }
        }
        stats.paused_for_secs = self.last_pause;
        stats.elapsed_secs = self.clock.now_secs().saturating_sub(start);
        Pass { results, stats }
    }

    /// Cache first (no request on a fresh hit), then the pause gate, then the network.
    fn check_player(&mut self, id: &str, stats: &mut PassStats) -> Outcome {
        if let Some(hit) = self.cache.get(id) {
            stats.hits += 1;
            return hit.clone();
        }
        stats.misses += 1;
        if self.is_paused() {
            return Outcome::Error(ErrorKind::Unavailable);
        }
        let outcome = self.fetch_and_evaluate(id);
        if matches!(outcome, Outcome::Verdict(_) | Outcome::Insufficient) {
            self.cache.insert(id, outcome.clone());
        }
        outcome
    }

    fn is_paused(&self) -> bool {
        self.paused_until.is_some_and(|until| self.clock.now_secs() < until)
    }

    /// Pauses the whole client. Without a usable `Retry-After`, the default applies.
    fn pause(&mut self, retry_after: Option<u64>) {
        let secs = retry_after.unwrap_or(self.config.default_pause_secs);
        self.paused_until = Some(self.clock.now_secs().saturating_add(secs));
        self.last_pause = Some(secs);
    }

    fn fetch_and_evaluate(&mut self, id: &str) -> Outcome {
        let profile = match self.gc_profile(id) {
            Ok(p) => p,
            Err(kind) => return Outcome::Error(kind),
        };
        let steam = {
            let client = SteamClient::new(&self.http, self.key.as_str());
            client
                .bans(id)
                .and_then(|bans| client.owned_games(id).map(|games| (bans, games)))
        };
        let (bans, games) = match steam {
            Ok(facts) => facts,
            Err(e) => return Outcome::Error(self.steam_error_kind(e)),
        };
        let private_games = games == Lookup::InsufficientData;
        let facts = SteamFacts { bans, games };
        let verdict = evaluate(&profile, &facts, &self.config.rules);
        if verdict.level == Level::None && private_games {
            Outcome::Insufficient
        } else {
            Outcome::Verdict(verdict)
        }
    }

    fn gc_profile(&mut self, id: &str) -> Result<GcProfile, ErrorKind> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ErrorKind::Unavailable);
        }
        let resp = self
            .http
            .get(&format!("{GC_PROFILE_BASE}{id}"))
            .map_err(|_| ErrorKind::Unavailable)?;
        match resp.status {
            200..=299 => parse_profile(&resp.body).map_err(|_| ErrorKind::ProfileUnrecognized),
            429 => {
                let secs = resp.header("retry-after").and_then(|v| v.trim().parse().ok());
                self.pause(secs);
                Err(ErrorKind::RateLimited)
            }
            _ => Err(ErrorKind::Unavailable),
        }
    }

    fn steam_error_kind(&mut self, e: SteamError) -> ErrorKind {
        match e {
            SteamError::RateLimited { retry_after_secs } => {
                self.pause(retry_after_secs);
                ErrorKind::RateLimited
            }
            SteamError::InvalidApiKey => ErrorKind::InvalidKey,
            _ => ErrorKind::Unavailable,
        }
    }
}

fn count_error(outcome: &Outcome, stats: &mut PassStats) {
    if let Outcome::Error(kind) = outcome {
        match kind {
            ErrorKind::Unavailable => stats.errors_unavailable += 1,
            ErrorKind::RateLimited => stats.errors_rate_limited += 1,
            ErrorKind::InvalidKey => stats.errors_invalid_key += 1,
            ErrorKind::ProfileUnrecognized => stats.errors_profile += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::{HttpResponse, TransportError};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const KEY: &str = "SECRETKEY-XYZ";

    #[derive(Clone)]
    struct FakeClock(Rc<Cell<u64>>);
    impl Clock for FakeClock {
        fn now_secs(&self) -> u64 {
            self.0.get()
        }
    }

    /// Fake network: a route function decides each response; every URL is recorded.
    struct Net<F: Fn(&str) -> Result<HttpResponse, TransportError>> {
        route: F,
        calls: RefCell<Vec<String>>,
    }

    impl<F: Fn(&str) -> Result<HttpResponse, TransportError>> HttpGet for Net<F> {
        fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
            self.calls.borrow_mut().push(url.to_string());
            (self.route)(url)
        }
    }

    fn resp(status: u16, body: &str) -> HttpResponse {
        HttpResponse { status, headers: vec![], body: body.to_string() }
    }

    fn gc_html(months: u32) -> String {
        format!(
            r#"<html><body><div>
<div><span>Steam ID 64</span><span>76561190000000001</span></div>
<div><span>Tempo de conta da Steam</span><span>{months} meses</span></div>
<div><span>K/D</span><span>???</span></div>
<div><span>5</span> <span>Partidas</span></div>
</div></body></html>"#
        )
    }

    /// Healthy player: GC ok, clean bans, owned CS2 for 100 h (no signal).
    fn healthy(url: &str) -> Result<HttpResponse, TransportError> {
        if url.contains(GC_PROFILE_BASE) {
            return Ok(resp(200, &gc_html(40)));
        }
        if url.contains("GetPlayerBans") {
            return Ok(resp(200, r#"{"players":[{"VACBanned":false,"CommunityBanned":false}]}"#));
        }
        if url.contains("GetOwnedGames") {
            return Ok(resp(
                200,
                r#"{"response":{"game_count":5,"games":[{"appid":730,"playtime_forever":6000}]}}"#,
            ));
        }
        Err(TransportError(format!("unexpected url {url}")))
    }

    fn ids(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{}", 1_000_001 + i)).collect()
    }

    fn clock_at(t: u64) -> (FakeClock, Rc<Cell<u64>>) {
        let cell = Rc::new(Cell::new(t));
        (FakeClock(cell.clone()), cell)
    }

    fn orch<F: Fn(&str) -> Result<HttpResponse, TransportError>>(
        net: &Net<F>,
        clock: FakeClock,
    ) -> Orchestrator<&Net<F>, FakeClock> {
        Orchestrator::new(net, KEY, Config::default(), clock)
    }

    #[test]
    fn cached_player_makes_no_request_on_second_pass() {
        let net = Net { route: healthy, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        let players = ids(2);
        o.run_pass(&players);
        let after_first = net.calls.borrow().len();
        assert!(after_first > 0);
        let second = o.run_pass(&players);
        assert_eq!(net.calls.borrow().len(), after_first, "second pass must not request");
        assert_eq!(second.stats.hits, 2);
        assert_eq!(second.stats.misses, 0);
    }

    #[test]
    fn concurrency_limit_is_respected_per_wave() {
        let net = Net { route: healthy, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(10));
        assert!(pass.stats.max_wave_size <= 4, "max_wave_size = {}", pass.stats.max_wave_size);
        assert_eq!(pass.stats.waves, 3);
    }

    #[test]
    fn one_player_transport_failure_does_not_cancel_others() {
        let route = |url: &str| {
            if url.ends_with("/1000002") {
                Err(TransportError("down".to_string()))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(3));
        assert_eq!(pass.results.len(), 3);
        assert_eq!(pass.results[1].outcome, Outcome::Error(ErrorKind::Unavailable));
        assert!(matches!(pass.results[0].outcome, Outcome::Verdict(_)));
        assert!(matches!(pass.results[2].outcome, Outcome::Verdict(_)));
        assert_eq!(pass.stats.errors_unavailable, 1);
    }

    #[test]
    fn rate_limited_pauses_whole_client_for_retry_after() {
        let route = |url: &str| {
            if url.contains("GetPlayerBans") && url.contains("steamids=1000001") {
                Ok(HttpResponse {
                    status: 429,
                    headers: vec![("Retry-After".to_string(), "30".to_string())],
                    body: String::new(),
                })
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(3));
        assert_eq!(pass.stats.paused_for_secs, Some(30));
        assert_eq!(pass.results[0].outcome, Outcome::Error(ErrorKind::RateLimited));
        assert_eq!(pass.results[1].outcome, Outcome::Error(ErrorKind::Unavailable));
        assert_eq!(pass.results[2].outcome, Outcome::Error(ErrorKind::Unavailable));
        // Only the GC page and bans of player 1 were requested; nothing during the pause.
        assert_eq!(net.calls.borrow().len(), 2);
    }

    #[test]
    fn requests_resume_after_pause_passes() {
        let route = |url: &str| {
            if url.contains("GetPlayerBans") && url.contains("steamids=1000001") {
                Ok(HttpResponse {
                    status: 429,
                    headers: vec![("Retry-After".to_string(), "30".to_string())],
                    body: String::new(),
                })
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        o.run_pass(&ids(1));
        t.set(1_000 + 29);
        let during = o.run_pass(&[String::from("1000002")]);
        assert_eq!(during.results[0].outcome, Outcome::Error(ErrorKind::Unavailable));
        t.set(1_000 + 30);
        let after = o.run_pass(&[String::from("1000002")]);
        assert!(matches!(after.results[0].outcome, Outcome::Verdict(_)));
    }

    #[test]
    fn sixty_players_none_lost() {
        let net = Net { route: healthy, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let players = ids(60);
        let pass = orch(&net, clock).run_pass(&players);
        assert_eq!(pass.results.len(), 60);
        let got: Vec<&str> = pass.results.iter().map(|r| r.id.as_str()).collect();
        let want: Vec<&str> = players.iter().map(String::as_str).collect();
        assert_eq!(got, want);
        assert_eq!(pass.stats.players, 60);
        assert_eq!(pass.stats.waves, 15);
    }

    #[test]
    fn private_steam_profile_is_insufficient_not_error() {
        let route = |url: &str| {
            if url.contains("GetOwnedGames") {
                Ok(resp(200, r#"{"response":{}}"#))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(pass.results[0].outcome, Outcome::Insufficient);
        assert_eq!(pass.results[0].level(), None);
    }

    #[test]
    fn ban_alerts_even_when_steam_profile_is_private() {
        let route = |url: &str| {
            if url.contains("GetOwnedGames") {
                Ok(resp(200, r#"{"response":{}}"#))
            } else if url.contains("GetPlayerBans") {
                Ok(resp(200, r#"{"players":[{"VACBanned":true,"NumberOfVACBans":1}]}"#))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(pass.results[0].level(), Some(Level::Alert));
    }

    #[test]
    fn rejected_key_is_error_and_key_never_appears_in_output() {
        let route = |url: &str| {
            if url.contains("GetPlayerBans") {
                Ok(resp(403, "Forbidden"))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(pass.results[0].outcome, Outcome::Error(ErrorKind::InvalidKey));
        assert_eq!(pass.stats.errors_invalid_key, 1);
        assert!(!format!("{pass:?}").contains(KEY));
    }

    #[test]
    fn unrecognized_gc_page_is_profile_error() {
        let route = |url: &str| {
            if url.contains(GC_PROFILE_BASE) {
                Ok(resp(200, "<html><body>fora do ar</body></html>"))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(pass.results[0].outcome, Outcome::Error(ErrorKind::ProfileUnrecognized));
        assert_eq!(pass.stats.errors_profile, 1);
    }

    #[test]
    fn errors_are_not_cached() {
        let route = |url: &str| {
            if url.contains(GC_PROFILE_BASE) {
                Err(TransportError("down".to_string()))
            } else {
                healthy(url)
            }
        };
        let net = Net { route, calls: RefCell::new(vec![]) };
        let (clock, _t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        o.run_pass(&ids(1));
        let before = net.calls.borrow().len();
        o.run_pass(&ids(1));
        assert!(net.calls.borrow().len() > before, "failed player must be retried");
    }
}
