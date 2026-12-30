#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub urgency: u8,
    pub expire_timeout_ms: i32,
    pub timestamp: u64,
    pub actions: Vec<(String, String)>,
}

/// Strips basic HTML/Pango tags and decodes common entities for clean plain-text display.
pub fn sanitize_body(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_html_markup_and_entities() {
        assert_eq!(
            sanitize_body("<b>New</b> message from <a href=\"x\">A &amp; B</a>"),
            "New message from A & B"
        );
    }
}
