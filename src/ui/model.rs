//! View-model da sobreposição da lobby (TASK-008). Puro: sem DOM, sem I/O.
//! O JS só desenha o que vem daqui. Todos os textos são exibidos em português.

use crate::rules::{Level, Reason};

/// Texto da faixa de alerta (única mensagem de "evite").
pub const BANNER_TEXT: &str = "Jogador suspeito — evite puxar partida contra ele";
/// Texto do tooltip quando o motivo não chega à interface.
pub const NO_REASONS_TEXT: &str = "Motivos não disponíveis nesta versão.";

/// Uma linha que o JS desenha ao lado do nome do jogador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerView {
    pub id: String,
    /// "warning", "alert", "neutral" ou "none" (sem selo).
    pub code: &'static str,
    pub label: &'static str,
    pub aria_label: &'static str,
    pub banner: bool,
    /// Motivos em texto (já desescapados); vazio quando não há motivo.
    pub reasons: String,
}

pub fn level_from_code(code: &str) -> Option<Level> {
    match code {
        "none" => Some(Level::None),
        "warning" => Some(Level::Warning),
        "alert" => Some(Level::Alert),
        _ => None,
    }
}

pub fn label(level: Level) -> &'static str {
    match level {
        Level::None => "",
        Level::Warning => "Aviso",
        Level::Alert => "Suspeito",
    }
}

pub fn aria_label(level: Level) -> &'static str {
    match level {
        Level::None => "",
        Level::Warning => "Aviso: sinais para observar neste jogador",
        Level::Alert => "Jogador suspeito: evite puxar partida contra ele",
    }
}

/// Só o alerta mostra a faixa. Aviso não.
pub fn shows_banner(level: Level) -> bool {
    level == Level::Alert
}

/// Texto de um motivo, com os dados que o geraram.
pub fn reason_text(reason: &Reason) -> String {
    match reason {
        Reason::VacBan {
            number_of_vac_bans,
            days_since_last_ban,
        } => {
            let mut text = "Banimento VAC".to_string();
            if let Some(n) = number_of_vac_bans {
                text.push_str(&format!(" ({n} no total)"));
            }
            text + &days_text(*days_since_last_ban)
        }
        Reason::CommunityBan {
            days_since_last_ban,
        } => "Banimento de comunidade".to_string() + &days_text(*days_since_last_ban),
        Reason::NewAccountLowCs2 {
            account_months,
            cs2_minutes,
        } => {
            let meses = if *account_months == 1 {
                "mês"
            } else {
                "meses"
            };
            format!(
                "conta Steam de {account_months} {meses}, {} h de CS2",
                cs2_minutes / 60
            )
        }
        Reason::FaceitBan { ban_reason, active } => {
            let mut text = "Banido na FACEIT".to_string();
            if let Some(reason) = ban_reason {
                text.push_str(&format!(": {reason}"));
            }
            match active {
                Some(true) => text.push_str(" (ban ativo)"),
                Some(false) => text.push_str(" (ban expirado)"),
                None => {}
            }
            text
        }
        Reason::StatsOutlier { kdr, threshold } => {
            format!("KDR {} (acima de {})", decimal(*kdr), decimal(*threshold))
        }
    }
}

fn days_text(days: Option<u32>) -> String {
    match days {
        Some(d) => format!(", último há {d} dias"),
        None => String::new(),
    }
}

fn decimal(v: f64) -> String {
    format!("{v:.2}").replace('.', ",")
}

/// Monta a linha de exibição para um estado vindo do `evaluate` (`warning`, `alert`,
/// `none`, `insufficient`, `error`). Estados sem dado viram texto neutro, nunca acusação.
pub fn view_for_status(id: &str, status: &str) -> PlayerView {
    let (code, label, aria_label, banner) = match status {
        "warning" => (
            "warning",
            label(Level::Warning),
            aria_label(Level::Warning),
            false,
        ),
        "alert" => ("alert", label(Level::Alert), aria_label(Level::Alert), true),
        "insufficient" => (
            "neutral",
            "Dados insuficientes",
            "Dados insuficientes para avaliar este jogador",
            false,
        ),
        "error" => (
            "unverified",
            "Não verificado",
            "Não foi possível verificar este jogador agora",
            false,
        ),
        _ => ("none", "", "", false),
    };
    PlayerView {
        id: id.to_string(),
        code,
        label,
        aria_label,
        banner,
        reasons: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_codes_map_to_levels() {
        assert_eq!(level_from_code("warning"), Some(Level::Warning));
        assert_eq!(level_from_code("alert"), Some(Level::Alert));
        assert_eq!(level_from_code("none"), Some(Level::None));
        assert_eq!(level_from_code("insufficient"), None);
    }

    #[test]
    fn level_to_label_and_aria_text() {
        assert_eq!(label(Level::Alert), "Suspeito");
        assert_eq!(label(Level::Warning), "Aviso");
        assert_eq!(label(Level::None), "");
        assert!(aria_label(Level::Alert).contains("suspeito"));
        assert!(aria_label(Level::Warning).contains("observar"));
    }

    #[test]
    fn only_alert_shows_banner() {
        assert!(shows_banner(Level::Alert));
        assert!(!shows_banner(Level::Warning));
        assert!(!shows_banner(Level::None));
    }

    #[test]
    fn banner_text_is_the_card_wording() {
        assert_eq!(
            BANNER_TEXT,
            "Jogador suspeito — evite puxar partida contra ele"
        );
    }

    #[test]
    fn reason_text_for_new_account() {
        let r = Reason::NewAccountLowCs2 {
            account_months: 2,
            cs2_minutes: 15 * 60,
        };
        assert_eq!(reason_text(&r), "conta Steam de 2 meses, 15 h de CS2");
        let one = Reason::NewAccountLowCs2 {
            account_months: 1,
            cs2_minutes: 59,
        };
        assert_eq!(reason_text(&one), "conta Steam de 1 mês, 0 h de CS2");
    }

    #[test]
    fn reason_text_for_bans_with_and_without_data() {
        let vac = Reason::VacBan {
            number_of_vac_bans: Some(2),
            days_since_last_ban: Some(30),
        };
        assert_eq!(
            reason_text(&vac),
            "Banimento VAC (2 no total), último há 30 dias"
        );
        let vac_unknown = Reason::VacBan {
            number_of_vac_bans: None,
            days_since_last_ban: None,
        };
        assert_eq!(reason_text(&vac_unknown), "Banimento VAC");
        let cban = Reason::CommunityBan {
            days_since_last_ban: Some(5),
        };
        assert_eq!(
            reason_text(&cban),
            "Banimento de comunidade, último há 5 dias"
        );
    }

    #[test]
    fn reason_text_for_kdr_uses_comma_decimal() {
        let r = Reason::StatsOutlier {
            kdr: 3.0,
            threshold: 2.0,
        };
        assert_eq!(reason_text(&r), "KDR 3,00 (acima de 2,00)");
    }

    #[test]
    fn status_warning_is_yellow_without_banner() {
        let v = view_for_status("1", "warning");
        assert_eq!(v.code, "warning");
        assert_eq!(v.label, "Aviso");
        assert!(!v.banner);
    }

    #[test]
    fn status_alert_is_red_with_banner_and_suspicious_aria() {
        let v = view_for_status("1", "alert");
        assert_eq!(v.code, "alert");
        assert!(v.banner);
        assert!(v.aria_label.contains("suspeito"));
    }

    #[test]
    fn insufficient_is_neutral_and_unverified_is_its_own_level_never_accusation() {
        let insufficient = view_for_status("1", "insufficient");
        assert_eq!(insufficient.code, "neutral");
        assert!(insufficient.label.contains("insuficientes"));
        let unverified = view_for_status("1", "error");
        assert_eq!(unverified.code, "unverified");
        assert_eq!(unverified.label, "Não verificado");
        for v in [insufficient, unverified] {
            assert!(!v.banner);
            assert!(!v.label.contains("uspeito"));
        }
    }

    #[test]
    fn none_and_unknown_have_no_seal() {
        assert_eq!(view_for_status("1", "none").code, "none");
        assert_eq!(view_for_status("1", "lixo").code, "none");
    }
}
