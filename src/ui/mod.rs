//! Camada visual da lobby (TASK-008). A lógica de texto fica em `model`, testada em Rust.
pub mod errors;
pub mod model;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

use crate::orchestrator::unescape_field;
use model::{view_for_status, PlayerView};

/// Lines are `ID<TAB>status[<TAB>reasons]` (the `lobby_players` reply, one per player).
/// The reasons column is optional (old two-column lines have none) and escaped.
pub fn view_lines(text: &str) -> Vec<PlayerView> {
    text.lines()
        .filter_map(|line| {
            let mut cols = line.splitn(3, '\t');
            let (id, status) = (cols.next()?, cols.next()?);
            let reasons = cols.next().unwrap_or("");
            let mut view = view_for_status(id, status);
            view.reasons = unescape_field(reasons);
            Some(view)
        })
        .filter(|v| !v.id.is_empty())
        .collect()
}

/// Hand-written JSON for the overlay (no serde: the crate has no extra dependencies).
pub fn view_json(views: &[PlayerView]) -> String {
    let items: Vec<String> = views
        .iter()
        .map(|v| {
            format!(
                r#"{{"id":{},"code":{},"label":{},"ariaLabel":{},"banner":{},"reasons":{}}}"#,
                json_str(&v.id),
                json_str(v.code),
                json_str(v.label),
                json_str(v.aria_label),
                v.banner,
                json_str(&v.reasons)
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Exported to JS for wasm32: lobby reply lines in, overlay view JSON out.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn overlay_view_json(lines: &str) -> String {
    view_json(&view_lines(lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_views_in_order() {
        let views = view_lines("111\talert\n222\tinsufficient\n333\twarning\n");
        let ids: Vec<&str> = views.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, ["111", "222", "333"]);
        assert_eq!(views[0].code, "alert");
        assert_eq!(views[2].code, "warning");
    }

    #[test]
    fn blank_and_malformed_lines_are_skipped() {
        assert!(view_lines("\n\nsem-tab\n").is_empty());
    }

    #[test]
    fn json_lists_every_field() {
        let json = view_json(&view_lines("111\talert\n"));
        assert_eq!(
            json,
            r#"[{"id":"111","code":"alert","label":"Suspeito","ariaLabel":"Jogador suspeito: evite puxar partida contra ele","banner":true,"reasons":""}]"#
        );
    }

    #[test]
    fn json_escapes_quotes_and_backslashes_in_ids() {
        let v = model::PlayerView {
            id: "a\"b\\c\n".to_string(),
            code: "none",
            label: "",
            aria_label: "",
            banner: false,
            reasons: String::new(),
        };
        assert!(view_json(&[v]).contains(r#""id":"a\"b\\c\n""#));
    }

    #[test]
    fn third_column_becomes_reasons_text() {
        let views = view_lines("111\twarning\tconta Steam de 2 meses, 15 h de CS2\n");
        assert_eq!(views[0].reasons, "conta Steam de 2 meses, 15 h de CS2");
        assert!(
            overlay_view_json("111\twarning\tconta Steam de 2 meses, 15 h de CS2\n")
                .contains(r#""reasons":"conta Steam de 2 meses, 15 h de CS2""#)
        );
    }

    #[test]
    fn two_column_lines_have_empty_reasons() {
        assert_eq!(view_lines("111\talert\n")[0].reasons, "");
        assert_eq!(view_lines("111\talert\t\n")[0].reasons, "");
    }

    #[test]
    fn escaped_tab_and_newline_in_reasons_are_restored() {
        let views = view_lines("111\talert\ta\\tb\\nc\n");
        assert_eq!(views[0].reasons, "a\tb\nc");
    }

    #[test]
    fn overlay_view_json_is_the_exported_entry() {
        assert_eq!(
            overlay_view_json("1\twarning\n"),
            view_json(&view_lines("1\twarning\n"))
        );
    }
}
