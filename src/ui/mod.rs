//! Camada visual da lobby (TASK-008). A lógica de texto fica em `model`, testada em Rust.
pub mod model;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

use model::{view_for_status, PlayerView};

/// Lines are `ID<TAB>status` (the `lobby_players` reply, one per player).
pub fn view_lines(text: &str) -> Vec<PlayerView> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(id, _)| !id.is_empty())
        .map(|(id, status)| view_for_status(id, status))
        .collect()
}

/// Hand-written JSON for the overlay (no serde: the crate has no extra dependencies).
pub fn view_json(views: &[PlayerView]) -> String {
    let items: Vec<String> = views
        .iter()
        .map(|v| {
            format!(
                r#"{{"id":{},"code":{},"label":{},"ariaLabel":{},"banner":{}}}"#,
                json_str(&v.id),
                json_str(v.code),
                json_str(v.label),
                json_str(v.aria_label),
                v.banner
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
            r#"[{"id":"111","code":"alert","label":"Suspeito","ariaLabel":"Jogador suspeito: evite puxar partida contra ele","banner":true}]"#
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
        };
        assert!(view_json(&[v]).contains(r#""id":"a\"b\\c\n""#));
    }

    #[test]
    fn overlay_view_json_is_the_exported_entry() {
        assert_eq!(overlay_view_json("1\twarning\n"), view_json(&view_lines("1\twarning\n")));
    }
}
