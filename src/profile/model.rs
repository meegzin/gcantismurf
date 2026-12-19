//! Tipos do perfil GC. Campos opcionais são `None` quando ausentes ou ocultos ("???").

use std::fmt;

/// Perfil público extraído de `gamersclub.com.br/jogador/<id>`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GcProfile {
    pub steam_id64: Option<String>,
    pub steam_account_months: Option<u32>,
    pub registered_at: Option<String>,
    pub kdr: Option<f64>,
    pub lobby_matches: Option<LobbyMatches>,
}

/// Contagem de partidas de lobby. Vitórias e derrotas podem estar ocultas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LobbyMatches {
    pub total: u32,
    pub wins: Option<u32>,
    pub losses: Option<u32>,
}

/// Erros do parser. Layout desconhecido falha explicitamente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    ProfileUnrecognized,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::ProfileUnrecognized => write!(f, "perfil GC não reconhecido"),
        }
    }
}

impl std::error::Error for ParseError {}
