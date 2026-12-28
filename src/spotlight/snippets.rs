//! Raycast-class Snippets engine with CRUD and dynamic placeholder expansion
//! (`{date}`, `{time}`, `{datetime}`, `{clipboard}`, `{uuid}`).

use super::calculator::{generate_uuid_v4, local_datetime_parts};
use super::data::fuzzy_score;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub keyword: String,
    pub content: String,
}

pub const SUPPORTED_PLACEHOLDERS: &[&str] =
    &["{date}", "{time}", "{datetime}", "{clipboard}", "{uuid}"];

pub fn default_snippets() -> Vec<Snippet> {
    vec![
        Snippet {
            id: "snip:date".into(),
            title: "Today's ISO Date".into(),
            keyword: "!date".into(),
            content: "{date}".into(),
        },
        Snippet {
            id: "snip:datetime".into(),
            title: "Current Timestamp".into(),
            keyword: "!now".into(),
            content: "{datetime}".into(),
        },
        Snippet {
            id: "snip:uuid".into(),
            title: "Fresh UUID v4".into(),
            keyword: "!uuid".into(),
            content: "{uuid}".into(),
        },
        Snippet {
            id: "snip:shrug".into(),
            title: "Shrug".into(),
            keyword: "!shrug".into(),
            content: r"¯\_(ツ)_/¯".into(),
        },
        Snippet {
            id: "snip:meeting".into(),
            title: "Meeting Notes Header".into(),
            keyword: "!meet".into(),
            content: "# Meeting Notes — {date}\n\n## Attendees\n- \n\n## Action Items\n- [ ] "
                .into(),
        },
        Snippet {
            id: "snip:quote".into(),
            title: "Markdown Quote Clipboard".into(),
            keyword: "!quote".into(),
            content: "> {clipboard}".into(),
        },
    ]
}

/// Expands dynamic snippet placeholders using the current local clock, clipboard, and fresh UUIDs.
pub fn expand_snippet(content: &str, clipboard: Option<&str>) -> String {
    let (y, m, d, hh, mm, ss) = local_datetime_parts();
    let date_str = format!("{y:04}-{m:02}-{d:02}");
    let time_str = format!("{hh:02}:{mm:02}");
    let datetime_str = format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}");
    let clip_str = clipboard.unwrap_or("");

    let mut out = content
        .replace("{datetime}", &datetime_str)
        .replace("{date}", &date_str)
        .replace("{time}", &time_str)
        .replace("{clipboard}", clip_str);

    // Replace each `{uuid}` with a distinct v4 UUID.
    while let Some(pos) = out.find("{uuid}") {
        let uuid = generate_uuid_v4();
        out.replace_range(pos..pos + 6, &uuid);
    }
    out
}

/// Lists which dynamic placeholders appear inside `content` (for UI inspector badges).
pub fn placeholders_in(content: &str) -> Vec<&'static str> {
    SUPPORTED_PLACEHOLDERS
        .iter()
        .copied()
        .filter(|p| content.contains(*p))
        .collect()
}

pub fn search_snippets<'a>(snippets: &'a [Snippet], query: &str) -> Vec<(i32, usize, &'a Snippet)> {
    let q = query.trim();
    if q.is_empty() {
        return snippets
            .iter()
            .enumerate()
            .map(|(i, s)| (100, i, s))
            .collect();
    }
    let mut hits: Vec<(i32, usize, &'a Snippet)> = snippets
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let kw_exact =
                (!s.keyword.is_empty() && s.keyword.eq_ignore_ascii_case(q)).then_some(1400);
            let kw_prefix = (!s.keyword.is_empty()
                && s.keyword
                    .to_ascii_lowercase()
                    .starts_with(&q.to_ascii_lowercase()))
            .then_some(850);
            let score = kw_exact
                .or(kw_prefix)
                .or_else(|| fuzzy_score(q, &s.title))
                .or_else(|| fuzzy_score(q, &s.keyword).map(|v| v + 60))
                .or_else(|| fuzzy_score(q, &s.content).map(|v| v - 80))?;
            Some((score, i, s))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.title.cmp(&b.2.title)));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_replaces_all_dynamic_tokens() {
        let expanded = expand_snippet(
            "Date:{date} Time:{time} Clip:{clipboard} Id:{uuid}",
            Some("abc"),
        );
        assert!(!expanded.contains("{date}"));
        assert!(!expanded.contains("{time}"));
        assert!(expanded.contains("Clip:abc"));
        assert!(!expanded.contains("{uuid}"));
        assert_eq!(
            placeholders_in("hi {date} {clipboard}"),
            vec!["{date}", "{clipboard}"]
        );
    }

    #[test]
    fn snippet_search_prioritizes_keyword() {
        let snips = default_snippets();
        let hits = search_snippets(&snips, "!shrug");
        assert_eq!(hits[0].2.id, "snip:shrug");
    }
}
