use std::collections::HashSet;
use std::path::Path;

use crate::ui::css::{CssLineMap, ResolvedCssBundle};

/// Result of running `CSS001`–`CSS003` lint checks over a stylesheet.
#[derive(Debug, Clone, Default)]
pub struct CssLintReport {
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

const CSS_AT_RULES: &[&str] = &[
    "define-color",
    "import",
    "media",
    "supports",
    "keyframes",
    "charset",
    "namespace",
    "font-face",
    "page",
    "layer",
    "starting-style",
    "container",
    "scope",
    "property",
];

/// Standard GTK4/Adwaita symbolic colors that may be referenced without a local `@define-color`.
const GTK_BUILTIN_COLORS: &[&str] = &[
    "theme_fg_color",
    "theme_text_color",
    "theme_bg_color",
    "theme_base_color",
    "theme_selected_bg_color",
    "theme_selected_fg_color",
    "insensitive_bg_color",
    "insensitive_fg_color",
    "insensitive_base_color",
    "theme_unfocused_fg_color",
    "theme_unfocused_text_color",
    "theme_unfocused_bg_color",
    "theme_unfocused_base_color",
    "theme_unfocused_selected_bg_color",
    "theme_unfocused_selected_fg_color",
    "unfocused_insensitive_color",
    "borders",
    "unfocused_borders",
    "warning_color",
    "error_color",
    "success_color",
    "accent_color",
    "accent_bg_color",
    "accent_fg_color",
    "window_bg_color",
    "window_fg_color",
    "view_bg_color",
    "view_fg_color",
    "headerbar_bg_color",
    "headerbar_fg_color",
    "card_bg_color",
    "card_fg_color",
    "popover_bg_color",
    "popover_fg_color",
    "dialog_bg_color",
    "dialog_fg_color",
    "sidebar_bg_color",
    "sidebar_fg_color",
];

fn web_only_prop_suggestion(prop: &str) -> Option<&'static str> {
    match prop {
        "width" => Some("gunakan 'min-width' di CSS atau atribut XML 'fixed-width' / 'width'"),
        "height" => Some("gunakan 'min-height' di CSS atau atribut XML 'height'"),
        "max-width" => {
            Some("gunakan atribut XML 'max-width' / 'fixed-width' (atau 'max-chars' pada <label>)")
        }
        "max-height" => Some("gunakan atribut XML 'max-height' pada <scroll> atau 'height'"),
        "gap" => {
            Some("gunakan atribut XML 'spacing' pada <box> atau 'row-spacing'/'col-spacing' pada <grid>")
        }
        "display" => {
            Some("GTK4 mengatur layout via container XML (<box>, <centerbox>, <grid>, <overlay>)")
        }
        "flex-direction" => {
            Some("gunakan atribut XML orientation=\"horizontal|vertical\" pada <box>/<centerbox>")
        }
        "justify-content" => {
            Some("gunakan 'halign'/'valign', 'hexpand'/'vexpand', atau <centerbox>")
        }
        "align-items" => Some("gunakan atribut XML 'halign'/'valign' pada widget child"),
        "text-align" => Some("gunakan atribut XML halign=\"start|center|end\" pada <label>"),
        "line-height" => {
            Some("GTK4 CSS tidak mendukung 'line-height'; atur via 'font-size', 'min-height', atau 'padding'")
        }
        "position" => {
            Some("gunakan <overlay> atau atribut layer-shell anchor=\"...\" pada <window>")
        }
        "z-index" => {
            Some("urutan tumpukan ditentukan oleh urutan child <overlay> atau layer=\"background|bottom|top|overlay\"")
        }
        "overflow" => Some("gunakan <scroll> atau ellipsize=\"end\" pada <label>"),
        "backdrop-filter" => {
            Some("gunakan warna transparan alpha(@bg_surface, 0.85) atau blur di compositor Niri")
        }
        "cursor" => Some("GTK4 CSS tidak mendukung properti 'cursor'"),
        _ => None,
    }
}

fn map_pos(line_map: Option<&CssLineMap>, fallback_label: &str, flat_line: usize) -> (String, usize) {
    if let Some(map) = line_map
        && flat_line >= 1
        && let Some((path, orig)) = map.get(flat_line - 1)
    {
        return (path.display().to_string(), *orig);
    }
    (fallback_label.to_owned(), flat_line.max(1))
}

/// Runs `CSS001`–`CSS003` over a fully resolved stylesheet bundle (preserving original
/// `@import` filenames and line numbers via `bundle.line_map`).
pub fn lint_css_bundle(bundle: &ResolvedCssBundle) -> CssLintReport {
    let fallback = bundle
        .files
        .first()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<style.css>".to_owned());
    lint_css_source(&fallback, &bundle.css, Some(&bundle.line_map))
}

/// Checks an inline XML `style="..."` attribute for `CSS001` (web-only properties) and
/// `CSS003` (unbalanced braces/parens or invalid declaration syntax).
pub fn lint_inline_css(pos: &str, raw_decl: &str) -> Vec<String> {
    let trimmed = raw_decl.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.contains('{') || trimmed.contains('}') {
        return vec![format!(
            "[CSS003] {pos}: inline style tidak boleh mengandung '{{' atau '}}'"
        )];
    }
    let wrapped = format!(".inline {{ {trimmed} }}");
    let rep = lint_css_declarations_only(pos, &wrapped, None, false);
    let mut out = rep.errors;
    out.extend(rep.warnings);
    out
}

/// Runs `CSS001`–`CSS003` on raw CSS source with an optional `line_map`.
pub fn lint_css_source(
    fallback_label: &str,
    css: &str,
    line_map: Option<&CssLineMap>,
) -> CssLintReport {
    let mut report = CssLintReport::default();

    // First check overall brace / comment / quote balance (`CSS003`).
    if let Err(err) = super::validate_css_syntax(Path::new(fallback_label), css) {
        let mapped = remap_balance_error(&err, line_map, fallback_label);
        report.errors.push(format!("[CSS003] {mapped}"));
        return report;
    }

    let inner = lint_css_declarations_only(fallback_label, css, line_map, true);
    report.warnings.extend(inner.warnings);
    report.errors.extend(inner.errors);
    report
}

fn remap_balance_error(err: &str, line_map: Option<&CssLineMap>, fallback_label: &str) -> String {
    let Some(rest) = err.strip_prefix(fallback_label).and_then(|s| s.strip_prefix(':')) else {
        return err.to_owned();
    };
    if let Some((line_str, msg)) = rest.split_once(':')
        && let Ok(flat_line) = line_str.parse::<usize>()
    {
        let (file, orig_line) = map_pos(line_map, fallback_label, flat_line);
        return format!("{file}:{orig_line}:1:{msg}");
    }
    err.to_owned()
}

fn collect_defined_colors(css: &str) -> HashSet<String> {
    let mut defined = HashSet::new();
    let mut in_comment = false;
    let mut in_string: Option<char> = None;
    let mut buf = String::new();
    let mut chars = css.chars().peekable();

    let flush = |chunk: &str, set: &mut HashSet<String>| {
        let t = chunk.trim();
        if let Some(rest) = t.strip_prefix("@define-color")
            && let Some(name) = rest.split_whitespace().next()
            && is_css_ident(name)
        {
            set.insert(name.to_owned());
        }
    };

    while let Some(ch) = chars.next() {
        if in_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_comment = false;
            }
            continue;
        }
        if let Some(q) = in_string {
            if ch == '\\' {
                chars.next();
            } else if ch == q {
                in_string = None;
            }
            continue;
        }
        match ch {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                in_comment = true;
            }
            '"' | '\'' => {
                in_string = Some(ch);
                buf.push(ch);
            }
            ';' | '{' | '}' => {
                flush(&buf, &mut defined);
                buf.clear();
            }
            _ => buf.push(ch),
        }
    }
    flush(&buf, &mut defined);
    defined
}

fn is_css_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '-')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn lint_css_declarations_only(
    fallback_label: &str,
    css: &str,
    line_map: Option<&CssLineMap>,
    check_tokens: bool,
) -> CssLintReport {
    let mut report = CssLintReport::default();
    let defined_colors = if check_tokens {
        collect_defined_colors(css)
    } else {
        HashSet::new()
    };
    let defined_list: Vec<&str> = defined_colors.iter().map(String::as_str).collect();

    let mut depth = 0usize;
    let mut in_comment = false;
    let mut in_string: Option<char> = None;
    let mut paren_depth = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;

    let mut chunk = String::new();
    let mut chunk_start: Option<(usize, usize)> = None;

    let mut chars = css.chars().peekable();
    while let Some(ch) = chars.next() {
        let cur_line = line;
        let cur_col = col;
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }

        if in_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                col += 1;
                in_comment = false;
            }
            continue;
        }
        if let Some(q) = in_string {
            chunk.push(ch);
            if ch == '\\' {
                if let Some(esc) = chars.next() {
                    chunk.push(esc);
                    if esc == '\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                }
            } else if ch == q {
                in_string = None;
            }
            continue;
        }

        match ch {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                col += 1;
                in_comment = true;
            }
            '"' | '\'' => {
                if chunk_start.is_none() {
                    chunk_start = Some((cur_line, cur_col));
                }
                in_string = Some(ch);
                chunk.push(ch);
            }
            '(' => {
                if chunk_start.is_none() {
                    chunk_start = Some((cur_line, cur_col));
                }
                paren_depth += 1;
                chunk.push(ch);
            }
            ')' => {
                if paren_depth == 0 {
                    let (file, orig_line) = map_pos(line_map, fallback_label, cur_line);
                    report.errors.push(format!(
                        "[CSS003] {file}:{orig_line}:{cur_col}: tanda ')' berlebih tanpa '(' pembuka"
                    ));
                } else {
                    paren_depth -= 1;
                }
                chunk.push(ch);
            }
            '{' if paren_depth == 0 => {
                depth += 1;
                chunk.clear();
                chunk_start = None;
            }
            '}' if paren_depth == 0 => {
                if depth > 0 {
                    let (sl, sc) = chunk_start.unwrap_or((cur_line, cur_col));
                    inspect_chunk(
                        &chunk,
                        sl,
                        sc,
                        depth,
                        fallback_label,
                        line_map,
                        check_tokens,
                        &defined_colors,
                        &defined_list,
                        &mut report,
                    );
                    depth -= 1;
                }
                chunk.clear();
                chunk_start = None;
            }
            ';' if paren_depth == 0 => {
                let (sl, sc) = chunk_start.unwrap_or((cur_line, cur_col));
                inspect_chunk(
                    &chunk,
                    sl,
                    sc,
                    depth,
                    fallback_label,
                    line_map,
                    check_tokens,
                    &defined_colors,
                    &defined_list,
                    &mut report,
                );
                chunk.clear();
                chunk_start = None;
            }
            _ => {
                if !ch.is_whitespace() && chunk_start.is_none() {
                    chunk_start = Some((cur_line, cur_col));
                }
                chunk.push(ch);
            }
        }
    }

    if paren_depth > 0 {
        let (file, orig_line) = map_pos(line_map, fallback_label, line);
        report.errors.push(format!(
            "[CSS003] {file}:{orig_line}:{col}: tanda '(' CSS tidak ditutup"
        ));
    }

    report
}

#[allow(clippy::too_many_arguments)]
fn inspect_chunk(
    raw: &str,
    flat_line: usize,
    col: usize,
    depth: usize,
    fallback_label: &str,
    line_map: Option<&CssLineMap>,
    check_tokens: bool,
    defined_colors: &HashSet<String>,
    defined_list: &[&str],
    report: &mut CssLintReport,
) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let (file, orig_line) = map_pos(line_map, fallback_label, flat_line);

    if trimmed.starts_with('@') {
        if check_tokens
            && let Some(rest) = trimmed.strip_prefix("@define-color")
            && let Some((_name, val)) = rest.trim_start().split_once(char::is_whitespace)
        {
            check_color_tokens(
                val,
                &file,
                orig_line,
                col,
                defined_colors,
                defined_list,
                &mut report.warnings,
            );
        }
        return;
    }

    if depth == 0 {
        return;
    }

    let Some((prop_raw, val_raw)) = split_first_colon_outside_quotes(trimmed) else {
        report.errors.push(format!(
            "[CSS003] {file}:{orig_line}:{col}: deklarasi CSS tidak valid tanpa ':' ('{}')",
            truncate_preview(trimmed, 48)
        ));
        return;
    };

    let prop = prop_raw.trim().to_ascii_lowercase();
    if prop.is_empty() {
        report.errors.push(format!(
            "[CSS003] {file}:{orig_line}:{col}: nama properti CSS kosong sebelum ':'"
        ));
        return;
    }
    if val_raw.trim().is_empty() {
        report.errors.push(format!(
            "[CSS003] {file}:{orig_line}:{col}: nilai properti '{prop}' kosong"
        ));
        return;
    }

    if let Some(suggestion) = web_only_prop_suggestion(&prop) {
        report.warnings.push(format!(
            "[CSS001] {file}:{orig_line}:{col}: properti web '{prop}' tidak didukung di GTK4 CSS; {suggestion}"
        ));
    }

    if check_tokens {
        check_color_tokens(
            val_raw,
            &file,
            orig_line,
            col,
            defined_colors,
            defined_list,
            &mut report.warnings,
        );
    }
}

fn split_first_colon_outside_quotes(s: &str) -> Option<(&str, &str)> {
    let mut in_string: Option<char> = None;
    let mut paren = 0usize;
    let mut iter = s.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if let Some(q) = in_string {
            if ch == '\\' {
                iter.next();
            } else if ch == q {
                in_string = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_string = Some(ch),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            ':' if paren == 0 => return Some((&s[..idx], &s[idx + 1..])),
            _ => {}
        }
    }
    None
}

fn check_color_tokens(
    value: &str,
    file: &str,
    line: usize,
    col: usize,
    defined: &HashSet<String>,
    defined_list: &[&str],
    warnings: &mut Vec<String>,
) {
    let mut in_string: Option<char> = None;
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = in_string {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == q {
                in_string = None;
            }
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_string = Some(ch);
            i += 1;
            continue;
        }
        if ch == '@' {
            let start = i + 1;
            let mut end = start;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || chars[end] == '_' || chars[end] == '-')
            {
                end += 1;
            }
            if end > start {
                let token: String = chars[start..end].iter().collect();
                if !CSS_AT_RULES.contains(&token.as_str())
                    && !defined.contains(&token)
                    && !GTK_BUILTIN_COLORS.contains(&token.as_str())
                {
                    let hint = crate::config::suggest_closest_key(&token, defined_list)
                        .map(|s| format!(" — maksud Anda '@{s}'?"))
                        .unwrap_or_default();
                    warnings.push(format!(
                        "[CSS002] {file}:{line}:{col}: token warna '@{token}' tidak terdefinisi di colors.css/style.css{hint}"
                    ));
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(if ch == '\n' { ' ' } else { ch });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css001_flags_web_properties_without_false_positives_on_gtk_properties() {
        let css = r#"
.card {
  width: 240px;
  height: 120px;
  max-width: 300px;
  max-height: 200px;
  gap: 8px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  align-items: center;
  text-align: center;
  line-height: 1.4;
  position: absolute;
  z-index: 10;
  overflow: hidden;
  backdrop-filter: blur(8px);
  cursor: pointer;
  /* Valid GTK4 properties that must NOT warn: */
  min-width: 120px;
  min-height: 24px;
  border-width: 1px;
  border-radius: 12px;
  padding: 8px;
  background-position: center;
}
"#;
        let rep = lint_css_source("test.css", css, None);
        assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
        for prop in [
            "width",
            "height",
            "max-width",
            "max-height",
            "gap",
            "display",
            "flex-direction",
            "justify-content",
            "align-items",
            "text-align",
            "line-height",
            "position",
            "z-index",
            "overflow",
            "backdrop-filter",
            "cursor",
        ] {
            assert!(
                rep.warnings
                    .iter()
                    .any(|w| w.contains("[CSS001]") && w.contains(&format!("'{prop}'"))),
                "missing CSS001 for '{prop}': {:?}",
                rep.warnings
            );
        }
        assert_eq!(rep.warnings.len(), 16, "{:?}", rep.warnings);
    }

    #[test]
    fn css002_flags_undefined_color_tokens_with_suggestion_and_ignores_strings() {
        let css = r#"
@define-color bg_surface #1f1e24;
@define-color accent_sky #b3d7e4;
@define-color derived alpha(@bg_surfce, 0.8);

.card {
  background-color: @bg_surface;
  color: @accent_sky;
  border-color: @missing_tok;
  box-shadow: 0 0 0 1px @window_bg_color;
}
"#;
        let rep = lint_css_source("colors.css", css, None);
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.contains("[CSS002]") && w.contains("@bg_surfce") && w.contains("@bg_surface")),
            "{:?}",
            rep.warnings
        );
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.contains("[CSS002]") && w.contains("@missing_tok")),
            "{:?}",
            rep.warnings
        );
        assert_eq!(rep.warnings.len(), 2, "{:?}", rep.warnings);
    }

    #[test]
    fn css003_flags_invalid_declarations_and_unbalanced_syntax() {
        let bad_decl = ".card {\n  broken_no_colon;\n  color: ;\n  background: alpha(@a, 0.5;\n}\n";
        let rep = lint_css_source("bad.css", bad_decl, None);
        assert!(
            rep.errors.iter().any(|e| e.contains("[CSS003]") && e.contains("tanpa ':'")),
            "{:?}",
            rep.errors
        );
        assert!(
            rep.errors.iter().any(|e| e.contains("[CSS003]") && e.contains("kosong")),
            "{:?}",
            rep.errors
        );
        assert!(
            rep.errors.iter().any(|e| e.contains("[CSS003]") && e.contains("'('")),
            "{:?}",
            rep.errors
        );

        let unclosed = ".card {\n  color: red;\n";
        let rep2 = lint_css_source("unclosed.css", unclosed, None);
        assert!(rep2.errors.iter().any(|e| e.contains("[CSS003]")));
    }

    #[test]
    fn inline_css_lint_reports_css001_and_css003() {
        let warns = lint_inline_css("a.xml:3:5", "width: 100px; background-color: @bg_elevated; gap: 4px");
        assert!(warns.iter().any(|w| w.contains("[CSS001]") && w.contains("'width'")));
        assert!(warns.iter().any(|w| w.contains("[CSS001]") && w.contains("'gap'")));
        assert_eq!(warns.len(), 2, "{warns:?}");

        let bad = lint_inline_css("a.xml:4:5", "color: red; } * { opacity: 0");
        assert!(bad.iter().any(|w| w.contains("[CSS003]")));
    }
}
