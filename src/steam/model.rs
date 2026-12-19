//! Data model for the Steam client (TASK-003).

/// Result of a lookup that may be empty because the profile is private.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup<T> {
    Found(T),
    InsufficientData,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSummary {
    /// `timecreated` from GetPlayerSummaries (unix seconds), when present.
    pub created_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bans {
    pub vac_banned: Option<bool>,
    pub community_banned: Option<bool>,
    pub number_of_vac_bans: Option<u32>,
    pub number_of_game_bans: Option<u32>,
    pub days_since_last_ban: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OwnedGames {
    pub game_count: Option<u32>,
    /// Playtime in minutes for CS2 (appid 730), when the game is owned.
    pub cs2_playtime_minutes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SteamError {
    InvalidSteamId,
    InvalidApiKey,
    RateLimited { retry_after_secs: Option<u64> },
    Http(u16),
    Transport(String),
    Parse(&'static str),
}

