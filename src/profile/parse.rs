use super::model::{GcProfile, LobbyMatches, ParseError};

/// Valor exibido quando a estatística é oculta (assinante).
const HIDDEN: &str = "???";

/// Rótulos conhecidos. Basta um deles no HTML para o layout ser reconhecido.
const LABELS: [&str; 7] = [
    "Steam ID 64",
    "Tempo de conta da Steam",
    "Registrado em",
    "K/D",
    "Partidas",
    "Vitórias",
    "Derrotas",
];

/// Extrai o perfil de um HTML da GC. Campos ausentes viram `None`.
pub fn parse_profile(html: &str) -> Result<GcProfile, ParseError> {
    let lines = text_lines(html);
    if !lines.iter().any(|line| is_label(line)) {
        return Err(ParseError::ProfileUnrecognized);
    }
    let lobby_matches = count_before(&lines, "Partidas").map(|total| LobbyMatches {
        total,
        wins: count_before(&lines, "Vitórias"),
        losses: count_before(&lines, "Derrotas"),
    });
    Ok(GcProfile {
        steam_id64: field(&lines, "Steam ID 64").filter(|v| v.chars().all(|c| c.is_ascii_digit())),
        steam_account_months: field(&lines, "Tempo de conta da Steam")
            .and_then(|v| v.split_whitespace().next()?.parse().ok()),
        registered_at: field(&lines, "Registrado em"),
        kdr: field(&lines, "K/D").and_then(|v| v.replace(',', ".").parse().ok()),
        lobby_matches,
    })
}

/// Converte HTML em linhas de texto: cada tag vira quebra de linha.
fn text_lines(html: &str) -> Vec<String> {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                text.push('\n');
            }
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            _ => text.push(ch),
        }
    }
    text.replace("&nbsp;", " ")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

fn is_label(line: &str) -> bool {
    LABELS.iter().any(|label| line.contains(label))
}

/// Valor de um rótulo: o texto após ele na mesma linha, ou a linha seguinte.
fn value_of(lines: &[String], label: &str) -> Option<String> {
    lines.iter().enumerate().find_map(|(i, line)| {
        let pos = line.find(label)?;
        let rest = line[pos + label.len()..].trim_start_matches([':', ' ']);
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
        lines.get(i + 1).filter(|next| !is_label(next)).cloned()
    })
}

/// Valor de um campo; `???` e ausência viram `None`.
fn field(lines: &[String], label: &str) -> Option<String> {
    value_of(lines, label).filter(|v| v != HIDDEN && !v.is_empty())
}

/// Número imediatamente antes de uma palavra ("57 Partidas"), na mesma linha ou na anterior.
fn count_before(lines: &[String], word: &str) -> Option<u32> {
    lines.iter().enumerate().find_map(|(i, line)| {
        let pos = line.find(word)?;
        let head = line[..pos].trim();
        let token = if head.is_empty() {
            lines.get(i.checked_sub(1)?)?.as_str()
        } else {
            head
        };
        token.split_whitespace().last()?.parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // HTML sintético. Nenhum dado real de jogador.
    const FIXTURE: &str = r#"<html><body>
<div class="perfil"><h1>Jogador Sintético</h1>
<div><span>Steam ID 64</span><span>76561190000000001</span></div>
<div><span>Tempo de conta da Steam</span><span>42 meses</span></div>
<div><span>Registrado em</span><span>01/02/2024</span></div>
<div><span>K/D</span><span>???</span></div>
<div><span>57</span> <span>Partidas</span></div>
<div><span>31</span> <span>Vitórias</span></div>
<div><span>26</span> <span>Derrotas</span></div>
</div></body></html>"#;

    #[test]
    fn extrai_steam_id64_com_rotulo_presente() {
        let profile = parse_profile(FIXTURE).unwrap();
        assert_eq!(profile.steam_id64.as_deref(), Some("76561190000000001"));
    }

    #[test]
    fn extrai_idade_da_conta_steam_em_meses() {
        let profile = parse_profile(FIXTURE).unwrap();
        assert_eq!(profile.steam_account_months, Some(42));
    }

    #[test]
    fn estatistica_oculta_vira_none() {
        let profile = parse_profile(FIXTURE).unwrap();
        assert_eq!(profile.kdr, None);
    }

    #[test]
    fn conta_partidas_de_lobby() {
        let profile = parse_profile(FIXTURE).unwrap();
        let lobby = profile.lobby_matches.unwrap();
        assert_eq!(lobby.total, 57);
        assert_eq!(lobby.wins, Some(31));
        assert_eq!(lobby.losses, Some(26));
    }

    #[test]
    fn extrai_data_de_registro() {
        let profile = parse_profile(FIXTURE).unwrap();
        assert_eq!(profile.registered_at.as_deref(), Some("01/02/2024"));
    }

    #[test]
    fn campo_ausente_nao_quebra_o_parse() {
        let sem_idade = FIXTURE.replace(
            "<div><span>Tempo de conta da Steam</span><span>42 meses</span></div>",
            "",
        );
        let profile = parse_profile(&sem_idade).expect("deve ser Ok");
        assert_eq!(profile.steam_account_months, None);
        assert_eq!(profile.steam_id64.as_deref(), Some("76561190000000001"));
    }

    #[test]
    fn steam_id_oculto_vira_none() {
        let oculto = FIXTURE.replace("76561190000000001", "???");
        let profile = parse_profile(&oculto).unwrap();
        assert_eq!(profile.steam_id64, None);
    }

    #[test]
    fn html_sem_rotulo_reconhecido_retorna_erro_tipado() {
        let html = "<html><body><p>Página fora do ar</p></body></html>";
        assert_eq!(parse_profile(html), Err(ParseError::ProfileUnrecognized));
    }
}
