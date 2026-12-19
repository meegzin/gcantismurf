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
//!
//! ## Pre-fetch bridge (MV3 service worker, async `fetch`)
//! Rust cannot await, so JS does the network I/O between two synchronous calls:
//! 1. `plan(ids, cache, now, faceit)`: text of URLs still needed (cache misses only).
//!    Steam URLs carry `{KEY}` instead of the key; JS substitutes it at fetch time.
//!    With `faceit`, round 1 also has the FACEIT lookup per player (`game_player_id`).
//! 2. JS fetches them (concurrency 4, retry with backoff on 429/5xx).
//!
//! 2b. (FACEIT only) `plan_faceit_bans(ids, cache, round1_responses, now)`: the bans URLs,
//!    which need the `player_id` from round 1. JS fetches them too, with the FACEIT key in
//!    the `Authorization: Bearer` header (never in the URL, never in Rust).
//!
//! 3. `evaluate(ids, cache, responses, now, key, faceit)`: replays all responses (both
//!    rounds) through the same orchestrator and returns one `ID<TAB>level` line per ID.
//!
//! Text formats (all lines end with `\n`):
//! - ids: one player ID per line; blank lines ignored.
//! - cache: `Cache::save_to_string` output with `encode_outcome` values; empty text = no entries.
//! - plan output: one URL per line.
//! - responses: `URL<TAB>status<TAB>retry-after-or-empty<TAB>body`, where `URL` is the
//!   planned (placeholder) URL and `body` is escaped (`\\`, `\n`, `\t`, `\r`).
//! - evaluate output: `ID<TAB>level<TAB>reasons` lines (level = none | warning | alert | insufficient | error;
//!   reasons = the reason texts joined by ` · `, escaped, empty when there are none),
//!   then a line `---CACHE---`, then the updated cache text (`save_to_string`). Failed players
//!   are not in the cache text.
//! - failure: a single `!ERR<TAB>message` line; the message is fixed text, never the key.
//!
//! The key is passed only to `evaluate`; it never appears in `plan` output or in
//! `evaluate` output.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::wasm_bindgen;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::cache::{Cache, Clock};
use crate::faceit::{FaceitBan, FaceitClient, FaceitError};
use crate::profile::{parse_profile, GcProfile};
use crate::rules::{
    evaluate_with_faceit, FaceitFacts, Level, Reason, RulesConfig, SteamFacts, Verdict,
};
use crate::steam::client::BANS_BATCH_MAX;
use crate::steam::{Bans, HttpGet, HttpResponse, Lookup, SteamClient, SteamError, TransportError};
use crate::ui::model::reason_text;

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
            cache_ttl_secs: 21_600,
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
    /// Whether the FACEIT ban signal is on (the JS side holds the key; see `faceit`).
    faceit: bool,
    /// Steam bans of this pass, from one batched call per group (see `prefetch_bans`).
    steam_bans: HashMap<String, Result<Bans, ErrorKind>>,
}

impl<H: HttpGet, C: Clock + Clone> Orchestrator<H, C> {
    pub fn new(http: H, key: impl Into<String>, config: Config, clock: C) -> Self {
        let cache = Cache::new(config.cache_ttl_secs, clock.clone());
        Self {
            http,
            key: key.into(),
            config,
            clock,
            cache,
            paused_until: None,
            last_pause: None,
            faceit: false,
            steam_bans: HashMap::new(),
        }
    }

    /// Turns the FACEIT signal on. Off by default: no FACEIT URL is planned or evaluated.
    pub fn with_faceit(mut self, enabled: bool) -> Self {
        self.faceit = enabled;
        self
    }

    /// Checks every ID and returns one result per ID, in input order.
    /// Sequential waves of at most `concurrency` players; a failure never stops the pass.
    pub fn run_pass(&mut self, ids: &[String]) -> Pass {
        let start = self.clock.now_secs();
        self.last_pause = None;
        let mut stats = PassStats {
            players: ids.len(),
            ..Default::default()
        };
        self.prefetch_bans(ids);
        let mut results = Vec::with_capacity(ids.len());
        for wave in ids.chunks(self.config.concurrency.max(1)) {
            stats.waves += 1;
            stats.max_wave_size = stats.max_wave_size.max(wave.len());
            for id in wave {
                let outcome = self.check_player(id, &mut stats);
                count_error(&outcome, &mut stats);
                results.push(PlayerResult {
                    id: id.clone(),
                    outcome,
                });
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
        // The batched bans call already failed for this player (a 429 hits every player in the batch).
        if let Some(Err(kind)) = self.steam_bans.get(id) {
            return Outcome::Error(*kind);
        }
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
        self.paused_until
            .is_some_and(|until| self.clock.now_secs() < until)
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
        // Bans come from the batched prefetch; a player it did not cover has no bans to read.
        let bans = match self.steam_bans.remove(id) {
            Some(Ok(bans)) => bans,
            Some(Err(kind)) => return Outcome::Error(kind),
            None => return Outcome::Error(ErrorKind::Unavailable),
        };
        let games = {
            let client = SteamClient::new(&self.http, self.key.as_str());
            client.owned_games(id)
        };
        let games = match games {
            Ok(games) => games,
            Err(e) => return Outcome::Error(self.steam_error_kind(e)),
        };
        let faceit = if self.faceit {
            match self.faceit_bans(id) {
                Ok(bans) => Some(FaceitFacts {
                    bans,
                    now_secs: self.clock.now_secs(),
                }),
                Err(kind) => return Outcome::Error(kind),
            }
        } else {
            None
        };
        let private_games = games == Lookup::InsufficientData;
        let facts = SteamFacts { bans, games };
        let verdict = evaluate_with_faceit(&profile, &facts, faceit, &self.config.rules);
        if verdict.level == Level::None && private_games {
            Outcome::Insufficient
        } else {
            Outcome::Verdict(verdict)
        }
    }

    /// One GetPlayerBans call per group of up to `BANS_BATCH_MAX` cache misses. Each player's
    /// result (or the group's error) is kept for `fetch_and_evaluate`. Skipped while paused.
    fn prefetch_bans(&mut self, ids: &[String]) {
        self.steam_bans.clear();
        for group in batch_groups(ids, &self.cache) {
            if self.is_paused() {
                break;
            }
            let res = {
                let client = SteamClient::new(&self.http, self.key.as_str());
                client.bans_batch(&group)
            };
            match res {
                Ok(map) => {
                    for id in group {
                        let entry = map.get(&id).cloned().ok_or(ErrorKind::Unavailable);
                        self.steam_bans.insert(id, entry);
                    }
                }
                Err(e) => {
                    let kind = self.steam_error_kind(e);
                    for id in group {
                        self.steam_bans.insert(id, Err(kind));
                    }
                }
            }
        }
    }

    fn gc_profile(&mut self, id: &str) -> Result<GcProfile, ErrorKind> {
        if !valid_id(id) {
            return Err(ErrorKind::Unavailable);
        }
        let resp = self
            .http
            .get(&format!("{GC_PROFILE_BASE}{id}"))
            .map_err(|_| ErrorKind::Unavailable)?;
        match resp.status {
            200..=299 => parse_profile(&resp.body).map_err(|_| ErrorKind::ProfileUnrecognized),
            429 => {
                let secs = resp
                    .header("retry-after")
                    .and_then(|v| v.trim().parse().ok());
                self.pause(secs);
                Err(ErrorKind::RateLimited)
            }
            _ => Err(ErrorKind::Unavailable),
        }
    }

    /// FACEIT lookup, then bans for the player it resolves to. No profile means no bans.
    /// A 403 is `Unavailable` here: the JS side reports the refused FACEIT key.
    fn faceit_bans(&mut self, id: &str) -> Result<Vec<FaceitBan>, ErrorKind> {
        let result = {
            let client = FaceitClient::new(&self.http);
            client.lookup(id).and_then(|player| match player {
                Some(player_id) => FaceitClient::new(&self.http).bans(&player_id),
                None => Ok(Vec::new()),
            })
        };
        result.map_err(|e| match e {
            FaceitError::RateLimited { retry_after_secs } => {
                self.pause(retry_after_secs);
                ErrorKind::RateLimited
            }
            _ => ErrorKind::Unavailable,
        })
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

/// Placeholder that stands in for the Steam key in planned URLs. JS replaces it at fetch time.
pub const KEY_PLACEHOLDER: &str = "{KEY}";

/// Clock fixed to the `now` the caller passed in.
#[derive(Clone, Copy)]
struct FixedClock(u64);

impl Clock for FixedClock {
    fn now_secs(&self) -> u64 {
        self.0
    }
}

/// One fetch result as JS returns it. `url` is the planned (placeholder) URL.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedResponse {
    pub url: String,
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn err_text(what: &str) -> String {
    format!("!ERR\t{what}\n")
}

/// Escapes `\`, tab, newline and carriage return so a field fits on one line.
pub fn escape_field(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

pub fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub fn parse_ids(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn format_responses(responses: &[FetchedResponse]) -> String {
    responses
        .iter()
        .map(|r| {
            format!(
                "{}\t{}\t{}\t{}\n",
                r.url,
                r.status,
                r.retry_after.as_deref().unwrap_or(""),
                escape_field(&r.body)
            )
        })
        .collect()
}

pub fn parse_responses(text: &str) -> Result<Vec<FetchedResponse>, String> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let mut parts = line.splitn(4, '\t');
            let (Some(url), Some(status), Some(retry), Some(body)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return Err("malformed response line".to_string());
            };
            let status = status
                .parse::<u16>()
                .map_err(|_| "bad status".to_string())?;
            Ok(FetchedResponse {
                url: url.to_string(),
                status,
                retry_after: (!retry.is_empty()).then(|| retry.to_string()),
                body: unescape_field(body),
            })
        })
        .collect()
}

fn level_code(level: Level) -> &'static str {
    match level {
        Level::None => "none",
        Level::Warning => "warning",
        Level::Alert => "alert",
    }
}

fn level_from_code(s: &str) -> Option<Level> {
    match s {
        "none" => Some(Level::None),
        "warning" => Some(Level::Warning),
        "alert" => Some(Level::Alert),
        _ => None,
    }
}

fn error_code(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Unavailable => "u",
        ErrorKind::RateLimited => "r",
        ErrorKind::InvalidKey => "k",
        ErrorKind::ProfileUnrecognized => "p",
    }
}

fn error_from_code(s: &str) -> Option<ErrorKind> {
    match s {
        "u" => Some(ErrorKind::Unavailable),
        "r" => Some(ErrorKind::RateLimited),
        "k" => Some(ErrorKind::InvalidKey),
        "p" => Some(ErrorKind::ProfileUnrecognized),
        _ => None,
    }
}

fn opt_text(v: Option<u32>) -> String {
    v.map_or_else(|| "-".to_string(), |n| n.to_string())
}

fn parse_opt(s: &str) -> Option<Option<u32>> {
    if s == "-" {
        Some(None)
    } else {
        s.parse().ok().map(Some)
    }
}

fn encode_reason(r: &Reason) -> String {
    match r {
        Reason::VacBan {
            number_of_vac_bans,
            days_since_last_ban,
        } => {
            format!(
                "vac,{},{}",
                opt_text(*number_of_vac_bans),
                opt_text(*days_since_last_ban)
            )
        }
        Reason::CommunityBan {
            days_since_last_ban,
        } => {
            format!("cban,{}", opt_text(*days_since_last_ban))
        }
        Reason::NewAccountLowCs2 {
            account_months,
            cs2_minutes,
        } => {
            format!("new,{account_months},{cs2_minutes}")
        }
        Reason::StatsOutlier { kdr, threshold } => format!("kdr,{kdr},{threshold}"),
        Reason::FaceitBan { ban_reason, active } => {
            let act = match active {
                Some(true) => "1",
                Some(false) => "0",
                None => "-",
            };
            let reason = ban_reason.as_deref().map_or_else(|| "-".to_string(), hex);
            format!("ffb,{act},{reason}")
        }
    }
}

fn decode_reason(s: &str) -> Option<Reason> {
    let fields: Vec<&str> = s.split(',').collect();
    match fields.as_slice() {
        ["vac", n, d] => Some(Reason::VacBan {
            number_of_vac_bans: parse_opt(n)?,
            days_since_last_ban: parse_opt(d)?,
        }),
        ["cban", d] => Some(Reason::CommunityBan {
            days_since_last_ban: parse_opt(d)?,
        }),
        ["new", m, c] => Some(Reason::NewAccountLowCs2 {
            account_months: m.parse().ok()?,
            cs2_minutes: c.parse().ok()?,
        }),
        ["kdr", k, t] => Some(Reason::StatsOutlier {
            kdr: k.parse().ok()?,
            threshold: t.parse().ok()?,
        }),
        ["ffb", a, r] => Some(Reason::FaceitBan {
            active: match *a {
                "1" => Some(true),
                "0" => Some(false),
                "-" => None,
                _ => return None,
            },
            ban_reason: if *r == "-" { None } else { Some(unhex(r)?) },
        }),
        _ => None,
    }
}

/// Hex of the UTF-8 bytes: the FACEIT reason may hold `,` `;` `|`, which the cache format uses.
fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// Cache value codec (`Cache::save_to_string` / `load_from_string`).
pub fn encode_outcome(o: &Outcome) -> String {
    match o {
        Outcome::Insufficient => "insufficient".to_string(),
        Outcome::Error(kind) => format!("error|{}", error_code(*kind)),
        Outcome::Verdict(v) => {
            let reasons: Vec<String> = v.reasons.iter().map(encode_reason).collect();
            format!("verdict|{}|{}", level_code(v.level), reasons.join(";"))
        }
    }
}

pub fn decode_outcome(s: &str) -> Option<Outcome> {
    let parts: Vec<&str> = s.splitn(3, '|').collect();
    match parts.as_slice() {
        ["insufficient"] => Some(Outcome::Insufficient),
        ["error", code] => Some(Outcome::Error(error_from_code(code)?)),
        ["verdict", level, rest] => {
            let reasons = rest
                .split(';')
                .filter(|r| !r.is_empty())
                .map(decode_reason)
                .collect::<Option<Vec<_>>>()?;
            Some(Outcome::Verdict(Verdict {
                level: level_from_code(level)?,
                reasons,
            }))
        }
        _ => None,
    }
}

/// Empty text means an empty cache; anything else must be a valid cache dump.
fn load_cache(text: &str, now: u64) -> Result<Cache<Outcome, FixedClock>, String> {
    let ttl = Config::default().cache_ttl_secs;
    if text.trim().is_empty() {
        return Ok(Cache::new(ttl, FixedClock(now)));
    }
    Cache::load_from_string(text, ttl, FixedClock(now), decode_outcome)
}

/// Records each requested URL and fails the request. Used only to build the
/// exact URLs `SteamClient` would send, with the placeholder in place of the key.
#[derive(Default)]
struct Recorder(RefCell<Vec<String>>);

impl HttpGet for Recorder {
    fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
        self.0.borrow_mut().push(url.to_string());
        Err(TransportError("plan only".to_string()))
    }
}

/// URLs still needed: the GC page plus Steam bans and games for each valid cache miss.
/// Duplicates are dropped; order follows the input.
fn plan_urls(ids: &[String], cache: &Cache<Outcome, FixedClock>, faceit: bool) -> Vec<String> {
    let rec = Recorder::default();
    let mut urls = Vec::new();
    for group in batch_groups(ids, cache) {
        let _ = SteamClient::new(&rec, KEY_PLACEHOLDER).bans_batch(&group);
        urls.extend(rec.0.borrow_mut().drain(..));
    }
    for id in ids {
        if !valid_id(id) || cache.get(id).is_some() {
            continue;
        }
        urls.push(format!("{GC_PROFILE_BASE}{id}"));
        let client = SteamClient::new(&rec, KEY_PLACEHOLDER);
        let _ = client.owned_games(id);
        if faceit {
            let _ = FaceitClient::new(&rec).lookup(id);
        }
        urls.extend(rec.0.borrow_mut().drain(..));
    }
    dedupe(urls)
}

/// URLs for FACEIT bans, round 2. Only players whose lookup answer (in `replay`) names a `player_id` get one.
fn plan_faceit_bans_urls(
    ids: &[String],
    cache: &Cache<Outcome, FixedClock>,
    replay: &Replay,
) -> Vec<String> {
    let rec = Recorder::default();
    let mut urls = Vec::new();
    for id in ids {
        if !valid_id(id) || cache.get(id).is_some() {
            continue;
        }
        if let Ok(Some(player_id)) = FaceitClient::new(replay).lookup(id) {
            let _ = FaceitClient::new(&rec).bans(&player_id);
            urls.extend(rec.0.borrow_mut().drain(..));
        }
    }
    dedupe(urls)
}

/// Valid cache misses in input order, split into groups of at most `BANS_BATCH_MAX`.
/// Plan and evaluation both call this on the same IDs and cache, so their groups match.
fn batch_groups<C: Clock>(ids: &[String], cache: &Cache<Outcome, C>) -> Vec<Vec<String>> {
    let misses: Vec<String> = ids
        .iter()
        .filter(|id| valid_id(id) && cache.get(id).is_none())
        .cloned()
        .collect();
    misses.chunks(BANS_BATCH_MAX).map(|c| c.to_vec()).collect()
}

fn dedupe(mut urls: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.retain(|u| seen.insert(u.clone()));
    urls
}

fn lines_of(urls: &[String]) -> String {
    urls.iter().map(|u| format!("{u}\n")).collect()
}

/// Bridge step 1 (no network). Returns the URLs to fetch, one per line. With `faceit`, also
/// the FACEIT lookup per player (round 1); the bans URLs come from `plan_faceit_bans` (round 2).
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn plan(ids_text: &str, cache_text: &str, now_secs: u32, faceit: bool) -> String {
    let Ok(cache) = load_cache(cache_text, u64::from(now_secs)) else {
        return err_text("bad cache text");
    };
    lines_of(&plan_urls(&parse_ids(ids_text), &cache, faceit))
}

/// Bridge step 1b (no network), FACEIT round 2. `responses_text` holds the round-1 answers
/// (same format as `evaluate`). Returns the bans URLs, one per line.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn plan_faceit_bans(
    ids_text: &str,
    cache_text: &str,
    responses_text: &str,
    now_secs: u32,
) -> String {
    let now = u64::from(now_secs);
    let (Ok(cache), Ok(replay)) = (
        load_cache(cache_text, now),
        build_replay(responses_text, ""),
    ) else {
        return err_text("bad cache or responses text");
    };
    lines_of(&plan_faceit_bans_urls(
        &parse_ids(ids_text),
        &cache,
        &replay,
    ))
}

/// Replays JS-collected responses. Request URLs are normalised to the placeholder
/// before lookup, so the real key is never needed inside the table.
struct Replay {
    key: String,
    responses: HashMap<String, HttpResponse>,
}

impl HttpGet for Replay {
    fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
        let normalised = normalise_url(url, &self.key);
        self.responses
            .get(&normalised)
            .cloned()
            .ok_or_else(|| TransportError("not fetched".to_string()))
    }
}

fn normalise_url(url: &str, key: &str) -> String {
    if key.is_empty() {
        url.to_string()
    } else {
        url.replace(key, KEY_PLACEHOLDER)
    }
}

/// Parses round answers into a replay table keyed by normalised URL (first answer per URL wins).
fn build_replay(responses_text: &str, key: &str) -> Result<Replay, String> {
    let mut responses = HashMap::new();
    for r in parse_responses(responses_text)? {
        let mut headers = Vec::new();
        if let Some(v) = r.retry_after {
            headers.push(("Retry-After".to_string(), v));
        }
        let http = HttpResponse {
            status: r.status,
            headers,
            body: r.body,
        };
        responses.entry(normalise_url(&r.url, key)).or_insert(http);
    }
    Ok(Replay {
        key: key.to_string(),
        responses,
    })
}

/// Third column of an `evaluate` line: the reason texts joined by ` · `, escaped. Empty for non-verdicts.
fn reasons_column(o: &Outcome) -> String {
    match o {
        Outcome::Verdict(v) => {
            let texts: Vec<String> = v.reasons.iter().map(reason_text).collect();
            escape_field(&texts.join(" · "))
        }
        _ => String::new(),
    }
}

fn outcome_text(o: &Outcome) -> &'static str {
    match o {
        Outcome::Verdict(v) => level_code(v.level),
        Outcome::Insufficient => "insufficient",
        Outcome::Error(_) => "error",
    }
}

/// Line that separates the verdict lines from the updated cache text in `evaluate` output.
pub const CACHE_SEPARATOR: &str = "---CACHE---\n";

/// Bridge step 2 (no network). Replays the responses (both FACEIT rounds included) through
/// the orchestrator and returns `ID<TAB>level` per ID, then `CACHE_SEPARATOR`, then the
/// updated cache text. The Steam key is used only to match URLs; `faceit` turns the FACEIT signal on.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn evaluate(
    ids_text: &str,
    cache_text: &str,
    responses_text: &str,
    now_secs: u32,
    key: &str,
    faceit: bool,
) -> String {
    let now = u64::from(now_secs);
    let Ok(cache) = load_cache(cache_text, now) else {
        return err_text("bad cache text");
    };
    let replay = build_replay(responses_text, key);
    let Ok(replay) = replay else {
        return err_text("bad responses text");
    };
    let mut orchestrator =
        Orchestrator::new(replay, key, Config::default(), FixedClock(now)).with_faceit(faceit);
    orchestrator.cache = cache;
    let pass = orchestrator.run_pass(&parse_ids(ids_text));
    let mut out: String = pass
        .results
        .iter()
        .map(|r| {
            let (id, level) = (escape_field(&r.id), outcome_text(&r.outcome));
            format!("{id}\t{level}\t{}\n", reasons_column(&r.outcome))
        })
        .collect();
    // Updated cache after the pass. Only verdicts and insufficient profiles were inserted, never errors.
    out.push_str(CACHE_SEPARATOR);
    out.push_str(&orchestrator.cache.save_to_string(encode_outcome));
    out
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
        HttpResponse {
            status,
            headers: vec![],
            body: body.to_string(),
        }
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
    /// A GetPlayerBans answer for every SteamId in the URL, as one batched call returns it.
    fn bans_for(url: &str) -> String {
        let ids = url
            .split("steamids=")
            .nth(1)
            .unwrap_or("")
            .split('&')
            .next()
            .unwrap_or("");
        let players: Vec<String> = ids
            .split(',')
            .filter(|id| !id.is_empty())
            .map(|id| format!(r#"{{"SteamId":"{id}","VACBanned":false,"CommunityBanned":false}}"#))
            .collect();
        format!(r#"{{"players":[{}]}}"#, players.join(","))
    }

    fn healthy(url: &str) -> Result<HttpResponse, TransportError> {
        if url.contains(GC_PROFILE_BASE) {
            return Ok(resp(200, &gc_html(40)));
        }
        if url.contains("GetPlayerBans") {
            return Ok(resp(200, &bans_for(url)));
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
        let net = Net {
            route: healthy,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        let players = ids(2);
        o.run_pass(&players);
        let after_first = net.calls.borrow().len();
        assert!(after_first > 0);
        let second = o.run_pass(&players);
        assert_eq!(
            net.calls.borrow().len(),
            after_first,
            "second pass must not request"
        );
        assert_eq!(second.stats.hits, 2);
        assert_eq!(second.stats.misses, 0);
    }

    #[test]
    fn concurrency_limit_is_respected_per_wave() {
        let net = Net {
            route: healthy,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(10));
        assert!(
            pass.stats.max_wave_size <= 4,
            "max_wave_size = {}",
            pass.stats.max_wave_size
        );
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(3));
        assert_eq!(pass.results.len(), 3);
        assert_eq!(
            pass.results[1].outcome,
            Outcome::Error(ErrorKind::Unavailable)
        );
        assert!(matches!(pass.results[0].outcome, Outcome::Verdict(_)));
        assert!(matches!(pass.results[2].outcome, Outcome::Verdict(_)));
        assert_eq!(pass.stats.errors_unavailable, 1);
    }

    #[test]
    fn rate_limited_pauses_whole_client_for_retry_after() {
        // One batched bans call covers all three players, so its 429 hits all three.
        let route = |url: &str| {
            if url.contains("GetPlayerBans") {
                Ok(HttpResponse {
                    status: 429,
                    headers: vec![("Retry-After".to_string(), "30".to_string())],
                    body: String::new(),
                })
            } else {
                healthy(url)
            }
        };
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(3));
        assert_eq!(pass.stats.paused_for_secs, Some(30));
        for r in &pass.results {
            assert_eq!(r.outcome, Outcome::Error(ErrorKind::RateLimited));
        }
        // Only the one batched bans call was sent: nothing else during or after the 429.
        assert_eq!(net.calls.borrow().len(), 1);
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        o.run_pass(&ids(1));
        t.set(1_000 + 29);
        let during = o.run_pass(&[String::from("1000002")]);
        assert_eq!(
            during.results[0].outcome,
            Outcome::Error(ErrorKind::Unavailable)
        );
        t.set(1_000 + 30);
        let after = o.run_pass(&[String::from("1000002")]);
        assert!(matches!(after.results[0].outcome, Outcome::Verdict(_)));
    }

    #[test]
    fn sixty_players_none_lost() {
        let net = Net {
            route: healthy,
            calls: RefCell::new(vec![]),
        };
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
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
                Ok(resp(
                    200,
                    r#"{"players":[{"SteamId":"1000001","VACBanned":true,"NumberOfVACBans":1}]}"#,
                ))
            } else {
                healthy(url)
            }
        };
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(
            pass.results[0].outcome,
            Outcome::Error(ErrorKind::InvalidKey)
        );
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let pass = orch(&net, clock).run_pass(&ids(1));
        assert_eq!(
            pass.results[0].outcome,
            Outcome::Error(ErrorKind::ProfileUnrecognized)
        );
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
        let net = Net {
            route,
            calls: RefCell::new(vec![]),
        };
        let (clock, _t) = clock_at(1_000);
        let mut o = orch(&net, clock);
        o.run_pass(&ids(1));
        let before = net.calls.borrow().len();
        o.run_pass(&ids(1));
        assert!(
            net.calls.borrow().len() > before,
            "failed player must be retried"
        );
    }
}

#[cfg(test)]
mod bridge_tests {
    use super::*;

    const SECRET: &str = "SECRETKEY-XYZ";

    /// A GetPlayerBans answer for every SteamId in the URL, as one batched call returns it.
    fn bans_for(url: &str) -> String {
        let ids = url
            .split("steamids=")
            .nth(1)
            .unwrap_or("")
            .split('&')
            .next()
            .unwrap_or("");
        let players: Vec<String> = ids
            .split(',')
            .filter(|id| !id.is_empty())
            .map(|id| format!(r#"{{"SteamId":"{id}","VACBanned":false,"CommunityBanned":false}}"#))
            .collect();
        format!(r#"{{"players":[{}]}}"#, players.join(","))
    }
    const GAMES_OK: &str =
        r#"{"response":{"game_count":5,"games":[{"appid":730,"playtime_forever":6000}]}}"#;

    fn gc_html() -> String {
        r#"<html><body><div>
<div><span>Steam ID 64</span><span>76561190000000001</span></div>
<div><span>Tempo de conta da Steam</span><span>40 meses</span></div>
<div><span>K/D</span><span>???</span></div>
<div><span>5</span> <span>Partidas</span></div>
</div></body></html>"#
            .to_string()
    }

    fn resp(url: &str, status: u16, retry_after: Option<&str>, body: &str) -> FetchedResponse {
        FetchedResponse {
            url: url.to_string(),
            status,
            retry_after: retry_after.map(str::to_string),
            body: body.to_string(),
        }
    }

    /// What a healthy JS fetch returns for one planned (placeholder) URL.
    fn healthy(url: &str) -> FetchedResponse {
        if url.starts_with(GC_PROFILE_BASE) {
            resp(url, 200, None, &gc_html())
        } else if url.contains("GetPlayerBans") {
            resp(url, 200, None, &bans_for(url))
        } else {
            resp(url, 200, None, GAMES_OK)
        }
    }

    fn ids_text(ids: &[&str]) -> String {
        ids.join("\n")
    }

    fn plan_lines(ids: &str, cache: &str) -> Vec<String> {
        plan(ids, cache, 1_000, false)
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Runs plan, "fetches" each planned URL with `f`, then evaluates the responses.
    fn run_bridge(ids: &str, cache: &str, f: impl Fn(&str) -> FetchedResponse) -> String {
        let urls = plan_lines(ids, cache);
        let fetched: Vec<FetchedResponse> = urls.iter().map(|u| f(u)).collect();
        evaluate(
            ids,
            cache,
            &format_responses(&fetched),
            1_000,
            SECRET,
            false,
        )
    }

    fn cache_with(id: &str, outcome: Outcome) -> String {
        let clock = FixedClock(1_000);
        let mut cache: Cache<Outcome, FixedClock> = Cache::new(3_600, clock);
        cache.insert(id, outcome);
        cache.save_to_string(encode_outcome)
    }

    /// Verdict lines of an `evaluate` output (everything before `---CACHE---`).
    fn verdict_section(out: &str) -> &str {
        out.split_once("---CACHE---\n")
            .map(|(v, _)| v)
            .expect("output has a ---CACHE--- section")
    }

    /// Updated cache text of an `evaluate` output (everything after `---CACHE---`).
    fn cache_section(out: &str) -> &str {
        out.split_once("---CACHE---\n")
            .map(|(_, c)| c)
            .expect("output has a ---CACHE--- section")
    }

    #[test]
    fn second_pass_with_persisted_cache_makes_no_requests() {
        let ids = ids_text(&["1000001", "1000002"]);
        let first = run_bridge(&ids, "", healthy);
        let persisted = cache_section(&first).to_string();
        assert!(persisted.contains("1000001") && persisted.contains("1000002"));
        assert_eq!(plan_lines(&ids, &persisted), Vec::<String>::new());
    }

    #[test]
    fn failed_players_are_not_written_to_persisted_cache() {
        let f = |url: &str| resp(url, 503, None, "");
        let out = run_bridge("1000001", "", f);
        assert_eq!(verdict_section(&out), "1000001\terror\t\n");
        assert!(!cache_section(&out).contains("1000001"));
    }

    #[test]
    fn escape_round_trips_special_characters() {
        let raw = "a\\b\tc\nd\re";
        let escaped = escape_field(raw);
        assert!(!escaped.contains('\t') && !escaped.contains('\n') && !escaped.contains('\r'));
        assert_eq!(unescape_field(&escaped), raw);
    }

    #[test]
    fn responses_round_trip_with_tabs_newlines_and_backslashes() {
        let original = vec![
            resp("https://x/{KEY}?a=1", 429, Some("30"), "l1\nl2\t\\x\r"),
            resp("https://y/", 200, None, ""),
        ];
        let text = format_responses(&original);
        assert_eq!(text.lines().count(), 2);
        assert_eq!(parse_responses(&text), Ok(original));
    }

    #[test]
    fn parse_responses_rejects_non_numeric_status() {
        assert!(parse_responses("https://x/\tabc\t\t\n").is_err());
    }

    #[test]
    fn ids_round_trip_skipping_blank_lines() {
        assert_eq!(
            parse_ids("  1000001\n\n1000002 \r\n"),
            vec!["1000001", "1000002"]
        );
        let ids = vec!["1".to_string(), "22".to_string()];
        assert_eq!(parse_ids(&ids.join("\n")), ids);
    }

    #[test]
    fn every_outcome_round_trips_through_cache_codec() {
        let cases = vec![
            Outcome::Insufficient,
            Outcome::Error(ErrorKind::Unavailable),
            Outcome::Error(ErrorKind::RateLimited),
            Outcome::Error(ErrorKind::InvalidKey),
            Outcome::Error(ErrorKind::ProfileUnrecognized),
            Outcome::Verdict(Verdict {
                level: Level::None,
                reasons: vec![],
            }),
            Outcome::Verdict(Verdict {
                level: Level::Alert,
                reasons: vec![
                    Reason::VacBan {
                        number_of_vac_bans: Some(2),
                        days_since_last_ban: None,
                    },
                    Reason::CommunityBan {
                        days_since_last_ban: Some(5),
                    },
                    Reason::NewAccountLowCs2 {
                        account_months: 3,
                        cs2_minutes: 600,
                    },
                    Reason::StatsOutlier {
                        kdr: 2.5,
                        threshold: 2.0,
                    },
                ],
            }),
        ];
        for case in cases {
            assert_eq!(decode_outcome(&encode_outcome(&case)), Some(case.clone()));
        }
    }

    #[test]
    fn cached_player_is_not_planned() {
        let cache = cache_with("1000001", Outcome::Insufficient);
        let lines = plan_lines("1000001\n1000002", &cache);
        assert_eq!(
            lines.len(),
            3,
            "only player 1000002 needs three requests: {lines:?}"
        );
        assert!(lines.iter().all(|l| !l.ends_with("/1000001")));
    }

    #[test]
    fn plan_lists_gc_and_steam_urls_with_placeholder_key() {
        let lines = plan_lines("1000001", "");
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("GetPlayerBans") && lines[0].contains("key={KEY}"));
        assert_eq!(lines[1], format!("{GC_PROFILE_BASE}1000001"));
        assert!(lines[2].contains("GetOwnedGames") && lines[2].contains("key={KEY}"));
        assert!(!lines.join("\n").contains(SECRET));
    }

    #[test]
    fn plan_skips_invalid_and_duplicate_ids() {
        let lines = plan_lines("1000001\n1000001\nabc\n\n1000002", "");
        assert_eq!(
            lines.len(),
            5,
            "two valid players: one batched bans call, then GC and owned games each: {lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("abc")));
    }

    #[test]
    fn bridge_round_trip_plan_fetch_evaluate_gives_levels() {
        let ids = ids_text(&["1000001", "1000002"]);
        let out = run_bridge(&ids, "", healthy);
        assert_eq!(verdict_section(&out), "1000001\tnone\t\n1000002\tnone\t\n");
        assert!(!out.contains(SECRET));
    }

    #[test]
    fn bridge_reports_insufficient_for_private_games() {
        let f = |url: &str| {
            if url.contains("GetOwnedGames") {
                resp(url, 200, None, r#"{"response":{}}"#)
            } else {
                healthy(url)
            }
        };
        assert_eq!(
            verdict_section(&run_bridge("1000001", "", f)),
            "1000001\tinsufficient\t\n"
        );
    }

    #[test]
    fn bridge_verdict_line_carries_reason_text() {
        let reason = Reason::NewAccountLowCs2 {
            account_months: 2,
            cs2_minutes: 15 * 60,
        };
        let verdict = Outcome::Verdict(Verdict {
            level: Level::Warning,
            reasons: vec![reason],
        });
        let out = evaluate(
            "1000001",
            &cache_with("1000001", verdict),
            "",
            1_000,
            SECRET,
            false,
        );
        assert_eq!(
            verdict_section(&out),
            "1000001\twarning\tconta Steam de 2 meses, 15 h de CS2\n"
        );
    }

    #[test]
    fn bridge_joins_several_reasons_with_middle_dot() {
        let reasons = vec![
            Reason::VacBan {
                number_of_vac_bans: Some(1),
                days_since_last_ban: Some(30),
            },
            Reason::StatsOutlier {
                kdr: 3.0,
                threshold: 2.0,
            },
        ];
        let verdict = Outcome::Verdict(Verdict {
            level: Level::Alert,
            reasons,
        });
        let out = evaluate(
            "1000001",
            &cache_with("1000001", verdict),
            "",
            1_000,
            SECRET,
            false,
        );
        assert_eq!(
            verdict_section(&out),
            "1000001\talert\tBanimento VAC (1 no total), último há 30 dias · KDR 3,00 (acima de 2,00)\n"
        );
    }

    #[test]
    fn bridge_uses_cache_without_any_response() {
        let verdict = Outcome::Verdict(Verdict {
            level: Level::Alert,
            reasons: vec![],
        });
        let cache = cache_with("1000001", verdict);
        let out = evaluate("1000001", &cache, "", 1_000, SECRET, false);
        assert_eq!(verdict_section(&out), "1000001\talert\t\n");
    }

    #[test]
    fn missing_response_is_error_and_key_never_echoed() {
        let out = evaluate("1000001", "", "", 1_000, SECRET, false);
        assert_eq!(verdict_section(&out), "1000001\terror\t\n");
        assert!(!out.contains(SECRET));
    }

    #[test]
    fn rejected_key_403_is_error_and_key_not_in_output() {
        let f = |url: &str| {
            if url.contains("GetPlayerBans") {
                resp(url, 403, None, "Forbidden")
            } else {
                healthy(url)
            }
        };
        let out = run_bridge("1000001", "", f);
        assert_eq!(verdict_section(&out), "1000001\terror\t\n");
        assert!(!out.contains(SECRET));
    }

    #[test]
    fn rate_limit_response_pauses_the_rest_of_the_pass() {
        let f = |url: &str| {
            if url.contains("GetPlayerBans") && url.contains("steamids=1000001") {
                resp(url, 429, Some("30"), "")
            } else {
                healthy(url)
            }
        };
        let out = run_bridge("1000001\n1000002", "", f);
        assert_eq!(
            verdict_section(&out),
            "1000001\terror\t\n1000002\terror\t\n"
        );
    }

    #[test]
    fn malformed_responses_return_err_text() {
        let out = evaluate("1000001", "", "garbage", 1_000, SECRET, false);
        assert!(out.starts_with("!ERR\t"), "{out}");
    }

    #[test]
    fn malformed_cache_text_returns_err_text() {
        let out = evaluate("1000001", "nonsense", "", 1_000, SECRET, false);
        assert!(out.starts_with("!ERR\t"), "{out}");
        assert!(plan("1000001", "nonsense", 1_000, false).starts_with("!ERR\t"));
    }
}

#[cfg(test)]
mod faceit_tests {
    use super::*;
    use crate::faceit::BASE_URL as FACEIT_BASE;
    use crate::steam::{HttpResponse, TransportError};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const KEY: &str = "SECRETKEY-XYZ";
    const ID: &str = "76561190000000001";
    const PLAYER: &str = "pid-abc-123";

    /// A GetPlayerBans answer for every SteamId in the URL, as one batched call returns it.
    fn bans_for(url: &str) -> String {
        let ids = url
            .split("steamids=")
            .nth(1)
            .unwrap_or("")
            .split('&')
            .next()
            .unwrap_or("");
        let players: Vec<String> = ids
            .split(',')
            .filter(|id| !id.is_empty())
            .map(|id| format!(r#"{{"SteamId":"{id}","VACBanned":false,"CommunityBanned":false}}"#))
            .collect();
        format!(r#"{{"players":[{}]}}"#, players.join(","))
    }
    const GAMES_OK: &str =
        r#"{"response":{"game_count":5,"games":[{"appid":730,"playtime_forever":6000}]}}"#;
    const GC_HTML: &str = r#"<html><body><div>
<div><span>Steam ID 64</span><span>76561190000000001</span></div>
<div><span>Tempo de conta da Steam</span><span>40 meses</span></div>
<div><span>K/D</span><span>???</span></div>
<div><span>5</span> <span>Partidas</span></div>
</div></body></html>"#;

    fn resp(url: &str, status: u16, retry_after: Option<&str>, body: &str) -> FetchedResponse {
        FetchedResponse {
            url: url.to_string(),
            status,
            retry_after: retry_after.map(str::to_string),
            body: body.to_string(),
        }
    }

    /// Round-1 answer for every Steam, GC and FACEIT lookup URL of a healthy player.
    fn round1(url: &str) -> FetchedResponse {
        if url.starts_with(GC_PROFILE_BASE) {
            resp(url, 200, None, GC_HTML)
        } else if url.contains("GetPlayerBans") {
            resp(url, 200, None, &bans_for(url))
        } else if url.contains("GetOwnedGames") {
            resp(url, 200, None, GAMES_OK)
        } else {
            resp(url, 200, None, &format!(r#"{{"player_id":"{PLAYER}"}}"#))
        }
    }

    fn ban_body(reason: &str, ban_end: u64) -> String {
        format!(r#"{{"start":0,"end":1,"items":[{{"reason":"{reason}","banEnd":{ban_end}}}]}}"#)
    }

    fn joined(responses: &[FetchedResponse]) -> String {
        format_responses(responses)
    }

    /// Plan round 1 (faceit on), answer it with `round1`, then plan round 2 for the bans.
    /// Returns the full responses text (both rounds) and the round-2 URLs.
    fn two_rounds(
        ids: &str,
        answer_bans: impl Fn(&str) -> FetchedResponse,
    ) -> (String, Vec<String>) {
        let urls1: Vec<String> = plan(ids, "", 1_000, true)
            .lines()
            .map(str::to_string)
            .collect();
        let mut all: Vec<FetchedResponse> = urls1.iter().map(|u| round1(u)).collect();
        let text1 = joined(&all);
        let urls2: Vec<String> = plan_faceit_bans(ids, "", &text1, 1_000)
            .lines()
            .map(str::to_string)
            .collect();
        all.extend(urls2.iter().map(|u| answer_bans(u)));
        (joined(&all), urls2)
    }

    fn verdict_fields(out: &str) -> Vec<Vec<String>> {
        verdict_lines(out)
            .into_iter()
            .map(|l| l.split('\t').map(str::to_string).collect())
            .collect()
    }

    fn verdict_lines(out: &str) -> Vec<String> {
        out.split(CACHE_SEPARATOR)
            .next()
            .unwrap()
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn plan_adds_faceit_lookup_without_any_key() {
        let out = plan(ID, "", 1_000, true);
        let lookup = format!("{FACEIT_BASE}/players?game=cs2&game_player_id={ID}");
        assert!(out.lines().any(|l| l == lookup), "{out}");
        assert!(!out.contains(KEY));
        assert!(out
            .lines()
            .filter(|l| l.contains("faceit"))
            .all(|l| !l.contains("{KEY}")));
    }

    #[test]
    fn plan_has_no_faceit_urls_when_key_not_configured() {
        let out = plan(ID, "", 1_000, false);
        assert!(!out.contains("open.faceit.com"));
    }

    #[test]
    fn faceit_bans_url_is_planned_only_after_lookup_answers() {
        let text1 = joined(&[round1(&format!(
            "{FACEIT_BASE}/players?game=cs2&game_player_id={ID}"
        ))]);
        let out = plan_faceit_bans(ID, "", &text1, 1_000);
        assert_eq!(out, format!("{FACEIT_BASE}/players/{PLAYER}/bans\n"));
        // No lookup answer, no bans URL.
        assert_eq!(plan_faceit_bans(ID, "", "", 1_000), "");
    }

    #[test]
    fn faceit_ban_alerts_through_the_two_round_bridge() {
        let (responses, _) = two_rounds(ID, |u| resp(u, 200, None, &ban_body("Cheating", 2_000)));
        let out = evaluate(ID, "", &responses, 1_000, KEY, true);
        let fields = verdict_fields(&out);
        assert_eq!(fields[0][1], "alert", "{out}");
        assert!(fields[0][2].contains("Banido na FACEIT: Cheating"), "{out}");
    }

    #[test]
    fn faceit_disabled_gives_no_faceit_signal_even_with_ban_in_responses() {
        let (responses, _) = two_rounds(ID, |u| resp(u, 200, None, &ban_body("Cheating", 2_000)));
        let out = evaluate(ID, "", &responses, 1_000, KEY, false);
        assert_eq!(verdict_fields(&out)[0][1], "none", "{out}");
    }

    #[test]
    fn player_without_faceit_profile_is_not_suspicious() {
        // Round 1 with the lookup answering 404: no bans URL is planned, and the verdict stays clean.
        let round1_text = joined(
            &plan(ID, "", 1_000, true)
                .lines()
                .map(|u| {
                    if u.contains("game_player_id") {
                        resp(u, 404, None, "")
                    } else {
                        round1(u)
                    }
                })
                .collect::<Vec<_>>(),
        );
        assert!(plan_faceit_bans(ID, "", &round1_text, 1_000).is_empty());
        let out = evaluate(ID, "", &round1_text, 1_000, KEY, true);
        assert_eq!(verdict_fields(&out)[0][1], "none", "{out}");
    }

    #[test]
    fn faceit_403_is_error_not_cached_and_key_never_echoed() {
        let (responses, _) = two_rounds(ID, |u| resp(u, 403, None, "Forbidden"));
        let out = evaluate(ID, "", &responses, 1_000, KEY, true);
        assert_eq!(verdict_fields(&out)[0][1], "error", "{out}");
        assert!(!out.contains(KEY));
        let cache = out.split(CACHE_SEPARATOR).nth(1).unwrap_or("");
        assert!(!cache.contains(ID), "errors must not be cached: {out}");
    }

    #[test]
    fn faceit_ban_reason_with_separators_survives_cache_codec() {
        let o = Outcome::Verdict(Verdict {
            level: Level::Alert,
            reasons: vec![Reason::FaceitBan {
                ban_reason: Some("a,b;c|d é".into()),
                active: Some(false),
            }],
        });
        assert_eq!(decode_outcome(&encode_outcome(&o)), Some(o));
        let none = Outcome::Verdict(Verdict {
            level: Level::Alert,
            reasons: vec![Reason::FaceitBan {
                ban_reason: None,
                active: None,
            }],
        });
        assert_eq!(decode_outcome(&encode_outcome(&none)), Some(none));
    }

    #[test]
    fn faceit_429_pauses_the_whole_client() {
        struct Route {
            calls: RefCell<Vec<String>>,
        }
        impl HttpGet for Route {
            fn get(&self, url: &str) -> Result<HttpResponse, TransportError> {
                self.calls.borrow_mut().push(url.to_string());
                let (status, headers, body) = if url.contains("/players?game=cs2") {
                    (
                        429,
                        vec![("Retry-After".to_string(), "30".to_string())],
                        String::new(),
                    )
                } else if url.starts_with(GC_PROFILE_BASE) {
                    (200, vec![], GC_HTML.to_string())
                } else if url.contains("GetPlayerBans") {
                    (200, vec![], bans_for(url))
                } else {
                    (200, vec![], GAMES_OK.to_string())
                };
                Ok(HttpResponse {
                    status,
                    headers,
                    body,
                })
            }
        }
        #[derive(Clone)]
        struct Clk(Rc<Cell<u64>>);
        impl Clock for Clk {
            fn now_secs(&self) -> u64 {
                self.0.get()
            }
        }
        let route = Route {
            calls: RefCell::new(vec![]),
        };
        let mut o = Orchestrator::new(
            &route,
            KEY,
            Config::default(),
            Clk(Rc::new(Cell::new(1_000))),
        )
        .with_faceit(true);
        let pass = o.run_pass(&[
            "76561190000000001".to_string(),
            "76561190000000002".to_string(),
        ]);
        assert_eq!(
            pass.results[0].outcome,
            Outcome::Error(ErrorKind::RateLimited)
        );
        assert_eq!(
            pass.results[1].outcome,
            Outcome::Error(ErrorKind::Unavailable)
        );
        // Player 2 is in the batched bans call (sent before the pause), but nothing else for it is sent.
        assert!(!route
            .calls
            .borrow()
            .iter()
            .any(|u| u.contains("76561190000000002") && !u.contains("GetPlayerBans")));
        assert_eq!(pass.stats.paused_for_secs, Some(30));
    }
}
