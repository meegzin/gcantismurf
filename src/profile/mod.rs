//! Parser do perfil público da GamersClub. Puro: sem I/O e sem rede.

pub mod model;
pub mod parse;

pub use model::{GcProfile, LobbyMatches, ParseError};
pub use parse::parse_profile;
