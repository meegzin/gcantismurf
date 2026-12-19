//! Pure extraction of visible player IDs from lobby HTML (TASK-006). Std only.
//!
//! A player link is an `<a>` whose `href` is `/jogador/<digits>` (optionally
//! prefixed by a scheme and host). Other links are ignored. IDs are
//! de-duplicated, keeping first-seen order.
//!
//! Empty input (no player links) behaviour:
//! - `extract_player_ids` returns an empty list (lobby with no rooms is not an error).
//! - `extract_player_ids_strict` returns `Err(ExtractError::NoPlayerLinks)`, so a
//!   changed GC DOM is detectable instead of silently looking like an empty lobby.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    NoPlayerLinks,
}

/// Lenient extraction: returns an empty list when no player links exist.
pub fn extract_player_ids(html: &str) -> Vec<String> {
    // ASCII lowercasing keeps byte offsets identical to `html`, so indices map 1:1.
    let lower = html.to_ascii_lowercase();
    let mut ids: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(off) = lower[pos..].find("<a") {
        let start = pos + off + 2;
        let Some(len) = lower[start..].find('>') else {
            break;
        };
        let (tag, tag_lower) = (&html[start..start + len], &lower[start..start + len]);
        pos = start + len + 1;
        // Require a tag boundary so `<abbr>` is not treated as `<a>`.
        if !(tag_lower.is_empty()
            || tag_lower.starts_with(|c: char| c.is_ascii_whitespace() || c == '/'))
        {
            continue;
        }
        if let Some(id) = href_of(tag, tag_lower).and_then(player_id_from_href) {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

/// Strict extraction: `Err(NoPlayerLinks)` when the HTML has no player links.
/// Use it to detect a changed GC DOM instead of treating it as an empty lobby.
pub fn extract_player_ids_strict(html: &str) -> Result<Vec<String>, ExtractError> {
    match extract_player_ids(html) {
        ids if ids.is_empty() => Err(ExtractError::NoPlayerLinks),
        ids => Ok(ids),
    }
}

/// Value of the `href` attribute inside one tag's text (quoted values only).
fn href_of<'a>(tag: &'a str, tag_lower: &str) -> Option<&'a str> {
    for (i, _) in tag_lower.match_indices("href") {
        let before_ok = i == 0 || tag_lower.as_bytes()[i - 1].is_ascii_whitespace();
        let rest = tag_lower[i + 4..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - rest.len() + 1; // skip '='
        let after_eq = tag[value_start..].trim_start();
        let value_start = tag.len() - after_eq.len();
        let quote = after_eq.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let body = &tag[value_start + 1..];
        return body.find(quote).map(|end| &body[..end]);
    }
    None
}

/// Digits of `/jogador/<digits>`, optionally behind `scheme://host`. Anything after
/// the digits must be `/`, `?` or `#`, or the link is not a player link.
fn player_id_from_href(href: &str) -> Option<&str> {
    let path = match href.find("://") {
        Some(i) => {
            let rest = &href[i + 3..];
            &rest[rest.find('/')?..]
        }
        None => href,
    };
    let digits = path.strip_prefix("/jogador/")?;
    let n = digits.bytes().take_while(u8::is_ascii_digit).count();
    match digits.as_bytes().get(n) {
        _ if n == 0 => None,
        None | Some(b'/' | b'?' | b'#') => Some(&digits[..n]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic fixture: made-up IDs, two rooms sharing player 1000002.
    const LOBBY: &str = r#"
      <html><body>
        <div class="sala">
          <a href="/jogador/1000001">Jogador Sintetico A</a>
          <a href="/jogador/1000002">Jogador Sintetico B</a>
          <a href='/campeonato/5000001'>Campeonato Sintetico</a>
        </div>
        <div class="sala">
          <a href="/jogador/1000002">Jogador Sintetico B</a>
          <a href="https://gamersclub.com.br/jogador/1000003?x=1">C</a>
          <a href="/jogador/1000003/perfil">C again</a>
          <a href="/jogador/abc">not numeric</a>
          <a class="x" href="/jogador/">empty</a>
        </div>
      </body></html>"#;

    #[test]
    fn extracts_ids_from_player_links() {
        let ids = extract_player_ids(LOBBY);
        assert_eq!(ids, vec!["1000001", "1000002", "1000003"]);
    }

    #[test]
    fn deduplicates_player_in_two_rooms() {
        let ids = extract_player_ids(LOBBY);
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(ids.len(), sorted.len());
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn ignores_non_player_links() {
        let ids = extract_player_ids(LOBBY);
        assert!(!ids.contains(&"5000001".to_string()));
        assert!(!ids.iter().any(|id| id == "abc" || id.is_empty()));
    }

    #[test]
    fn lenient_returns_empty_list_without_error_when_no_rooms() {
        let html = "<html><body><p>Nenhuma sala aberta</p></body></html>";
        assert!(extract_player_ids(html).is_empty());
    }

    #[test]
    fn strict_errors_when_no_player_links() {
        let html = "<html><body><p>Nenhuma sala aberta</p></body></html>";
        assert_eq!(
            extract_player_ids_strict(html),
            Err(ExtractError::NoPlayerLinks)
        );
    }

    #[test]
    fn strict_matches_lenient_when_links_exist() {
        assert_eq!(
            extract_player_ids_strict(LOBBY),
            Ok(extract_player_ids(LOBBY))
        );
    }
}
