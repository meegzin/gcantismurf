//! Regras de suspeita (TASK-005). Avaliação pura: sem I/O, sem relógio, sem rede.
//! Os limiares são provisórios (TBD, product owner) e vivem em `RulesConfig`.

use crate::faceit::FaceitBan;
use crate::profile::model::GcProfile;
use crate::steam::model::{Bans, Lookup, OwnedGames};

/// Nível final exibido ao usuário. A ordem de declaração define a gravidade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    None,
    Warning,
    Alert,
}

/// Motivo de um sinal. Cada variante carrega o dado que o gerou, para a UI exibir.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    VacBan {
        number_of_vac_bans: Option<u32>,
        days_since_last_ban: Option<u32>,
    },
    CommunityBan {
        days_since_last_ban: Option<u32>,
    },
    NewAccountLowCs2 {
        account_months: u32,
        cs2_minutes: u32,
    },
    StatsOutlier {
        kdr: f64,
        threshold: f64,
    },
    /// Ban registrado na FACEIT (TASK-014). `active` é `None` quando a resposta não traz o fim do ban.
    FaceitBan {
        ban_reason: Option<String>,
        active: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub level: Level,
    pub reasons: Vec<Reason>,
}

/// Dados Steam já parseados. `bans` vem do cliente sem `Lookup`; `games` pode ser `InsufficientData`.
#[derive(Debug, Clone, PartialEq)]
pub struct SteamFacts {
    pub bans: Bans,
    pub games: Lookup<OwnedGames>,
}

/// Dados da FACEIT já lidos. `None` na avaliação significa "sem chave" ou "jogador sem perfil FACEIT".
#[derive(Debug, Clone, PartialEq)]
pub struct FaceitFacts {
    pub bans: Vec<FaceitBan>,
    /// Instante da checagem (unix s), para decidir se um ban com fim ainda está ativo.
    pub now_secs: u64,
}

/// Limiares e tabela de níveis. Todos os valores são provisórios.
#[derive(Debug, Clone, PartialEq)]
pub struct RulesConfig {
    /// Conta Steam com até este número de meses é "nova" (inclusive). TBD (product owner)
    pub new_account_max_months: u32,
    /// CS2 com até este número de horas é "pouco" (inclusive). TBD (product owner)
    pub low_cs2_max_hours: u32,
    /// KDR maior ou igual a este valor gera sinal (inclusive). TBD (product owner)
    pub kdr_outlier_min: f64,
    /// Nível de VAC ou banimento de comunidade. TBD (product owner)
    pub ban_level: Level,
    /// Nível do padrão conta nova + pouco CS2. TBD (product owner)
    pub new_account_level: Level,
    /// Nível do padrão estatística alta. TBD (product owner)
    pub stats_level: Level,
    /// Quantos motivos (sinais) somados elevam o veredito a alerta. TBD (product owner)
    pub signals_for_alert: usize,
    /// Nível de qualquer ban registrado na FACEIT. Decisão do product owner (TASK-014): alerta.
    pub faceit_ban_level: Level,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            new_account_max_months: 3,         // TBD (product owner)
            low_cs2_max_hours: 20,             // TBD (product owner)
            kdr_outlier_min: 2.0,              // TBD (product owner)
            ban_level: Level::Alert,           // TBD (product owner)
            new_account_level: Level::Warning, // TBD (product owner)
            stats_level: Level::Warning,       // TBD (product owner)
            signals_for_alert: 2,              // TBD (product owner)
            faceit_ban_level: Level::Alert,    // Decisão do product owner (TASK-014)
        }
    }
}

/// Avalia o perfil. Cada padrão produz motivos com seu nível; o veredito é o maior nível,
/// elevado a alerta quando o número de motivos atinge `signals_for_alert`.
/// Dados ausentes (`None`, `InsufficientData`) nunca geram sinal.
pub fn evaluate(profile: &GcProfile, steam: &SteamFacts, config: &RulesConfig) -> Verdict {
    evaluate_with_faceit(profile, steam, None, config)
}

/// Como `evaluate`, com o sinal de ban da FACEIT (padrão 4, TASK-014). `None` não gera sinal.
pub fn evaluate_with_faceit(
    profile: &GcProfile,
    steam: &SteamFacts,
    faceit: Option<FaceitFacts>,
    config: &RulesConfig,
) -> Verdict {
    let mut signals: Vec<(Reason, Level)> = ban_signals(&steam.bans, config);
    signals.extend(new_account_signal(profile, &steam.games, config));
    signals.extend(stats_signal(profile, config));
    signals.extend(faceit.as_ref().and_then(|f| faceit_signal(f, config)));

    let mut level = signals.iter().map(|(_, l)| *l).max().unwrap_or(Level::None);
    if !signals.is_empty() && signals.len() >= config.signals_for_alert {
        level = level.max(Level::Alert);
    }
    Verdict {
        level,
        reasons: signals.into_iter().map(|(r, _)| r).collect(),
    }
}

/// Padrão 1: VAC e banimento de comunidade. Só `Some(true)` conta.
fn ban_signals(bans: &Bans, config: &RulesConfig) -> Vec<(Reason, Level)> {
    let mut out = Vec::new();
    if bans.vac_banned == Some(true) {
        out.push((
            Reason::VacBan {
                number_of_vac_bans: bans.number_of_vac_bans,
                days_since_last_ban: bans.days_since_last_ban,
            },
            config.ban_level,
        ));
    }
    if bans.community_banned == Some(true) {
        out.push((
            Reason::CommunityBan {
                days_since_last_ban: bans.days_since_last_ban,
            },
            config.ban_level,
        ));
    }
    out
}

/// Padrão 2: conta Steam nova (meses do perfil GC) com pouco CS2. Exige os dois dados.
fn new_account_signal(
    profile: &GcProfile,
    games: &Lookup<OwnedGames>,
    config: &RulesConfig,
) -> Option<(Reason, Level)> {
    let months = profile.steam_account_months?;
    let Lookup::Found(owned) = games else {
        return None;
    };
    let minutes = owned.cs2_playtime_minutes?;
    let is_new = months <= config.new_account_max_months;
    let is_low = u64::from(minutes) <= u64::from(config.low_cs2_max_hours) * 60;
    (is_new && is_low).then_some({
        (
            Reason::NewAccountLowCs2 {
                account_months: months,
                cs2_minutes: minutes,
            },
            config.new_account_level,
        )
    })
}

/// Padrão 3: KDR acima do limiar. Ausente (oculto) não é avaliado.
fn stats_signal(profile: &GcProfile, config: &RulesConfig) -> Option<(Reason, Level)> {
    let kdr = profile.kdr?;
    (kdr >= config.kdr_outlier_min).then_some({
        (
            Reason::StatsOutlier {
                kdr,
                threshold: config.kdr_outlier_min,
            },
            config.stats_level,
        )
    })
}

/// Padrão 4: ban na FACEIT. Qualquer ban registrado gera o sinal (decisão do product owner).
/// Prefere um ban ativo, ou o primeiro quando nenhum está ativo.
fn faceit_signal(facts: &FaceitFacts, config: &RulesConfig) -> Option<(Reason, Level)> {
    let is_active = |b: &FaceitBan| b.ends_at_secs.is_none_or(|end| end > facts.now_secs);
    let ban = facts
        .bans
        .iter()
        .find(|b| is_active(b))
        .or(facts.bans.first())?;
    Some((
        Reason::FaceitBan {
            ban_reason: ban.ban_reason.clone(),
            active: ban.ends_at_secs.map(|end| end > facts.now_secs),
        },
        config.faceit_ban_level,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::model::GcProfile;

    fn cfg() -> RulesConfig {
        RulesConfig::default()
    }

    fn clean_bans() -> Bans {
        Bans::default()
    }

    fn steam(bans: Bans, games: Lookup<OwnedGames>) -> SteamFacts {
        SteamFacts { bans, games }
    }

    fn games(cs2_minutes: Option<u32>) -> Lookup<OwnedGames> {
        Lookup::Found(OwnedGames {
            game_count: Some(10),
            cs2_playtime_minutes: cs2_minutes,
        })
    }

    fn profile(months: Option<u32>, kdr: Option<f64>) -> GcProfile {
        GcProfile {
            steam_account_months: months,
            kdr,
            ..Default::default()
        }
    }

    #[test]
    fn vac_ban_alerts_with_reason_data() {
        let bans = Bans {
            vac_banned: Some(true),
            number_of_vac_bans: Some(1),
            days_since_last_ban: Some(30),
            ..Default::default()
        };
        let v = evaluate(
            &profile(None, None),
            &steam(bans, Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::Alert);
        assert!(v.reasons.contains(&Reason::VacBan {
            number_of_vac_bans: Some(1),
            days_since_last_ban: Some(30),
        }));
    }

    #[test]
    fn community_ban_alerts() {
        let bans = Bans {
            community_banned: Some(true),
            days_since_last_ban: Some(5),
            ..Default::default()
        };
        let v = evaluate(
            &profile(None, None),
            &steam(bans, Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::Alert);
        assert_eq!(
            v.reasons,
            vec![Reason::CommunityBan {
                days_since_last_ban: Some(5)
            }]
        );
    }

    #[test]
    fn clean_bans_are_not_a_signal() {
        let bans = Bans {
            vac_banned: Some(false),
            community_banned: Some(false),
            ..Default::default()
        };
        let v = evaluate(
            &profile(None, None),
            &steam(bans, Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
        assert!(v.reasons.is_empty());
    }

    #[test]
    fn new_account_with_low_cs2_hours_warns_alone() {
        let v = evaluate(
            &profile(Some(2), None),
            &steam(clean_bans(), games(Some(15 * 60))),
            &cfg(),
        );
        assert_eq!(v.level, Level::Warning);
        assert_eq!(
            v.reasons,
            vec![Reason::NewAccountLowCs2 {
                account_months: 2,
                cs2_minutes: 900
            }]
        );
    }

    #[test]
    fn insufficient_steam_data_never_signals_new_account() {
        // Conta nova no perfil, mas Steam sem dados de CS2: nenhum sinal de conta nova.
        let v = evaluate(
            &profile(Some(1), None),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
        assert!(v.reasons.is_empty());
    }

    #[test]
    fn fully_insufficient_profile_gives_none() {
        let v = evaluate(
            &GcProfile::default(),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
        assert!(v.reasons.is_empty());
    }

    #[test]
    fn hidden_stats_are_not_evaluated_as_zero() {
        // KDR oculto (None) não vira 0 nem gera StatsOutlier.
        let v = evaluate(
            &profile(None, None),
            &steam(clean_bans(), games(None)),
            &cfg(),
        );
        assert!(!v
            .reasons
            .iter()
            .any(|r| matches!(r, Reason::StatsOutlier { .. })));
        assert_eq!(v.level, Level::None);
    }

    #[test]
    fn hidden_cs2_hours_do_not_trigger_new_account_pattern() {
        let v = evaluate(
            &profile(Some(1), None),
            &steam(clean_bans(), games(None)),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
    }

    #[test]
    fn high_kdr_alone_warns_with_data() {
        let v = evaluate(
            &profile(None, Some(3.0)),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::Warning);
        assert_eq!(
            v.reasons,
            vec![Reason::StatsOutlier {
                kdr: 3.0,
                threshold: 2.0
            }]
        );
    }

    #[test]
    fn two_patterns_escalate_to_alert_by_default() {
        // Conta nova + pouco CS2 (padrão 2) + KDR alto (padrão 3): dois motivos -> alerta.
        let v = evaluate(
            &profile(Some(1), Some(3.0)),
            &steam(clean_bans(), games(Some(60))),
            &cfg(),
        );
        assert_eq!(v.level, Level::Alert);
        assert_eq!(v.reasons.len(), 2);
    }

    #[test]
    fn signals_for_alert_is_configurable() {
        let mut config = cfg();
        config.signals_for_alert = 3;
        let v = evaluate(
            &profile(Some(1), Some(3.0)),
            &steam(clean_bans(), games(Some(60))),
            &config,
        );
        assert_eq!(v.level, Level::Warning);
    }

    #[test]
    fn ban_level_is_configurable() {
        let mut config = cfg();
        config.ban_level = Level::Warning;
        let bans = Bans {
            vac_banned: Some(true),
            ..Default::default()
        };
        let v = evaluate(
            &profile(None, None),
            &steam(bans, Lookup::InsufficientData),
            &config,
        );
        assert_eq!(v.level, Level::Warning);
    }

    #[test]
    fn new_account_months_boundary_is_inclusive() {
        let max = cfg().new_account_max_months;
        let at = evaluate(
            &profile(Some(max), None),
            &steam(clean_bans(), games(Some(60))),
            &cfg(),
        );
        let over = evaluate(
            &profile(Some(max + 1), None),
            &steam(clean_bans(), games(Some(60))),
            &cfg(),
        );
        assert_eq!(at.level, Level::Warning);
        assert_eq!(over.level, Level::None);
    }

    #[test]
    fn cs2_hours_boundary_is_inclusive() {
        let max_min = cfg().low_cs2_max_hours * 60;
        let at = evaluate(
            &profile(Some(1), None),
            &steam(clean_bans(), games(Some(max_min))),
            &cfg(),
        );
        let over = evaluate(
            &profile(Some(1), None),
            &steam(clean_bans(), games(Some(max_min + 1))),
            &cfg(),
        );
        assert_eq!(at.level, Level::Warning);
        assert_eq!(over.level, Level::None);
    }

    #[test]
    fn kdr_boundary_is_inclusive() {
        let min = cfg().kdr_outlier_min;
        let at = evaluate(
            &profile(None, Some(min)),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        let below = evaluate(
            &profile(None, Some(min - 0.01)),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(at.level, Level::Warning);
        assert_eq!(below.level, Level::None);
    }

    #[test]
    fn nan_kdr_is_not_a_signal() {
        let v = evaluate(
            &profile(None, Some(f64::NAN)),
            &steam(clean_bans(), Lookup::InsufficientData),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
    }

    fn faceit_facts(bans: Vec<FaceitBan>, now_secs: u64) -> FaceitFacts {
        FaceitFacts { bans, now_secs }
    }

    fn ban(reason: &str, ends_at_secs: Option<u64>) -> FaceitBan {
        FaceitBan {
            ban_reason: Some(reason.to_string()),
            ends_at_secs,
        }
    }

    #[test]
    fn faceit_ban_alerts_with_reason_faceit_ban() {
        let facts = faceit_facts(vec![ban("Cheating", Some(2_000))], 1_000);
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            Some(facts),
            &cfg(),
        );
        assert_eq!(v.level, Level::Alert);
        assert!(v.reasons.contains(&Reason::FaceitBan {
            ban_reason: Some("Cheating".into()),
            active: Some(true),
        }));
    }

    #[test]
    fn faceit_ban_past_its_end_is_still_a_signal_marked_expired() {
        let facts = faceit_facts(vec![ban("Cheating", Some(500))], 1_000);
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            Some(facts),
            &cfg(),
        );
        assert_eq!(v.level, Level::Alert);
        assert!(v.reasons.contains(&Reason::FaceitBan {
            ban_reason: Some("Cheating".into()),
            active: Some(false),
        }));
    }

    #[test]
    fn faceit_ban_without_end_time_has_unknown_activity() {
        let facts = faceit_facts(vec![ban("Cheating", None)], 1_000);
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            Some(facts),
            &cfg(),
        );
        assert!(v.reasons.contains(&Reason::FaceitBan {
            ban_reason: Some("Cheating".into()),
            active: None,
        }));
    }

    #[test]
    fn faceit_without_bans_gives_no_faceit_signal() {
        let facts = faceit_facts(vec![], 1_000);
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            Some(facts),
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
        assert!(!v
            .reasons
            .iter()
            .any(|r| matches!(r, Reason::FaceitBan { .. })));
    }

    #[test]
    fn player_not_on_faceit_or_key_not_configured_gives_no_signal() {
        // `None` covers both "no FACEIT key" and "player has no FACEIT profile".
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            None,
            &cfg(),
        );
        assert_eq!(v.level, Level::None);
        assert!(v.reasons.is_empty());
    }

    #[test]
    fn faceit_ban_level_is_configurable() {
        let mut config = cfg();
        config.faceit_ban_level = Level::Warning;
        let facts = faceit_facts(vec![ban("Cheating", None)], 1_000);
        let v = evaluate_with_faceit(
            &profile(None, None),
            &steam(clean_bans(), Lookup::InsufficientData),
            Some(facts),
            &config,
        );
        assert_eq!(v.level, Level::Warning);
    }
}
