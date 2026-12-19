//! Estados que não são veredito (TASK-010): sem chave, chave recusada, Steam fora do ar,
//! limite de requisições e falha da checagem. Puro: sem DOM, sem I/O. O JS só desenha o
//! `Notice` na faixa. Nenhuma mensagem contém a chave, uma URL, nem a resposta bruta da Steam.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// Estado detectado numa passada da lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Nenhuma chave Steam salva.
    NoKey,
    /// A Steam respondeu 403 para a chave.
    KeyRefused,
    /// A Steam não respondeu (rede, 5xx). Os selos ficam "não verificado".
    Unavailable,
    /// Limite de requisições (429). Segundos de espera, quando a Steam informou.
    RateLimited(Option<u32>),
    /// A checagem falhou antes de chegar à Steam (plano ou avaliação).
    CheckFailed,
}

/// Mensagem curta para a faixa. `action_label`, quando existe, abre as configurações.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub action_label: Option<&'static str>,
}

const ACTION_OPTIONS: &str = "Configurar chave";

pub fn notice(problem: Problem) -> Notice {
    let (text, action_label) = match problem {
        Problem::NoKey => (
            "Configure sua chave Steam para verificar os jogadores da lobby.".to_string(),
            Some(ACTION_OPTIONS),
        ),
        Problem::KeyRefused => (
            "A Steam recusou sua chave Steam. Confira a chave nas configurações.".to_string(),
            Some(ACTION_OPTIONS),
        ),
        Problem::Unavailable => (
            "A Steam não respondeu agora. Jogadores sem resposta aparecem como não verificados."
                .to_string(),
            None,
        ),
        Problem::RateLimited(Some(secs)) => (
            format!("A Steam limitou as consultas. Tente de novo em {secs} s."),
            None,
        ),
        Problem::RateLimited(None) => (
            "A Steam limitou as consultas. Tente de novo em instantes.".to_string(),
            None,
        ),
        Problem::CheckFailed => (
            "Não foi possível verificar a lobby agora. Recarregue a página.".to_string(),
            None,
        ),
    };
    Notice { text, action_label }
}

/// Reads the code the service worker sends. `retry_after_secs == 0` means "not known".
pub fn problem_from_code(code: &str, retry_after_secs: u32) -> Option<Problem> {
    match code {
        "no_key" => Some(Problem::NoKey),
        "key_refused" => Some(Problem::KeyRefused),
        "unavailable" => Some(Problem::Unavailable),
        "rate_limited" => Some(Problem::RateLimited(
            (retry_after_secs > 0).then_some(retry_after_secs),
        )),
        "check_failed" => Some(Problem::CheckFailed),
        _ => None,
    }
}

/// JSON for the overlay: `{"text":...,"actionLabel":...|null}`, or `null` for an unknown code.
pub fn notice_json(code: &str, retry_after_secs: u32) -> String {
    let Some(problem) = problem_from_code(code, retry_after_secs) else {
        return "null".to_string();
    };
    let n = notice(problem);
    let action = match n.action_label {
        Some(label) => format!("\"{label}\""),
        None => "null".to_string(),
    };
    format!(r#"{{"text":"{}","actionLabel":{action}}}"#, n.text)
}

/// Exported to JS for wasm32: problem code (+ retry seconds, 0 = unknown) in, notice JSON out.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen(js_name = problemNoticeJson))]
pub fn problem_notice_json(code: &str, retry_after_secs: u32) -> String {
    notice_json(code, retry_after_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_asks_to_configure_with_an_action() {
        let n = notice(Problem::NoKey);
        assert!(n.text.contains("Configure"));
        assert_eq!(n.action_label, Some("Configurar chave"));
    }

    #[test]
    fn key_refused_says_so_and_never_shows_key_or_url() {
        let n = notice(Problem::KeyRefused);
        assert!(n.text.contains("recusou"));
        assert!(!n.text.contains("key="));
        assert!(!n.text.contains("http"));
        assert_eq!(n.action_label, Some("Configurar chave"));
    }

    #[test]
    fn unavailable_has_no_action_and_says_not_verified() {
        let n = notice(Problem::Unavailable);
        assert!(n.text.contains("não verificados"));
        assert_eq!(n.action_label, None);
    }

    #[test]
    fn rate_limited_shows_wait_in_seconds_when_known() {
        assert!(notice(Problem::RateLimited(Some(30))).text.contains("30 s"));
        let unknown = notice(Problem::RateLimited(None)).text;
        assert!(!unknown.chars().any(|c| c.is_ascii_digit()));
    }

    #[test]
    fn zero_retry_after_means_unknown() {
        assert_eq!(
            problem_from_code("rate_limited", 0),
            Some(Problem::RateLimited(None))
        );
        assert_eq!(
            problem_from_code("rate_limited", 12),
            Some(Problem::RateLimited(Some(12)))
        );
    }

    #[test]
    fn unknown_codes_map_to_nothing() {
        assert_eq!(problem_from_code("lixo", 0), None);
        assert_eq!(notice_json("lixo", 0), "null");
    }

    #[test]
    fn notice_json_carries_text_and_action_label() {
        let json = notice_json("no_key", 0);
        assert!(json.contains(r#""actionLabel":"Configurar chave""#));
        assert!(json.starts_with(r#"{"text":"Configure"#));
        assert!(notice_json("unavailable", 0).contains(r#""actionLabel":null"#));
    }

    #[test]
    fn export_matches_the_mapping() {
        assert_eq!(
            problem_notice_json("check_failed", 0),
            notice_json("check_failed", 0)
        );
    }
}
