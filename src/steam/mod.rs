//! Steam Web API client with private-profile handling (TASK-003). Std only.

pub mod client;
pub mod model;
pub mod validate;

pub(crate) mod json;

pub use client::{HttpGet, HttpResponse, SteamClient, TransportError};
pub use model::{Bans, Lookup, OwnedGames, PlayerSummary, SteamError};
