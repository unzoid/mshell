//! Quicklinks, built-in Web Search Bangs, Automatic URL detection, and Fallback Searches.

use super::calculator::percent_encode;
use super::data::fuzzy_score;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quicklink {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url_template: String,
    pub custom: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackSearch {
    pub id: &'static str,
    pub title: String,
    pub subtitle: String,
    pub url: Option<String>,
    pub is_siri: bool,
}

pub fn builtin_quicklinks() -> Vec<Quicklink> {
    let rows = [
        (
            "ql:g",
            "Google Search",
            "g",
            "https://www.google.com/search?q={query}",
        ),
        (
            "ql:gh",
            "GitHub Search",
            "gh",
            "https://github.com/search?q={query}",
        ),
        (
            "ql:yt",
            "YouTube Search",
            "yt",
            "https://www.youtube.com/results?search_query={query}",
        ),
        (
            "ql:w",
            "Wikipedia",
            "w",
            "https://en.wikipedia.org/wiki/Special:Search?search={query}",
        ),
        (
            "ql:r",
            "Reddit Search",
            "r",
            "https://www.reddit.com/search/?q={query}",
        ),
        (
            "ql:mdn",
            "MDN Web Docs",
            "mdn",
            "https://developer.mozilla.org/en-US/search?q={query}",
        ),
        (
            "ql:crates",
            "crates.io",
            "crates",
            "https://crates.io/search?q={query}",
        ),
        (
            "ql:npm",
            "npm Registry",
            "npm",
            "https://www.npmjs.com/search?q={query}",
        ),
        (
            "ql:maps",
            "Google Maps",
            "maps",
            "https://www.google.com/maps/search/{query}",
        ),
        (
            "ql:ddg",
            "DuckDuckGo",
            "ddg",
            "https://duckduckgo.com/?q={query}",
        ),
        (
            "ql:so",
            "Stack Overflow",
            "so",
            "https://stackoverflow.com/search?q={query}",
        ),
    ];
    rows.into_iter()
        .map(|(id, name, keyword, url_template)| Quicklink {
            id: id.into(),
            name: name.into(),
            keyword: keyword.into(),
            url_template: url_template.into(),
            custom: false,
        })
        .collect()
}

pub fn resolve_url(template: &str, query: &str) -> String {
    let q = query.trim();
    if template.contains("{query}") {
        if q.is_empty() {
            // Strip query path/params and open site root if no search term given.
            if let Some(scheme_end) = template.find("://") {
                let rest = &template[scheme_end + 3..];
                if let Some(slash) = rest.find('/') {
                    return template[..scheme_end + 3 + slash].to_string();
                }
            }
            template.replace("{query}", "")
        } else {
            template.replace("{query}", &percent_encode(q))
        }
    } else {
        template.to_string()
    }
}

/// Matches a bang query like `g rust gpui`, `gh unzoid`, or a direct custom quicklink keyword.
pub fn match_bang<'a>(
    quicklinks: &'a [Quicklink],
    input: &str,
) -> Option<(&'a Quicklink, String, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((kw, rest)) = trimmed.split_once(' ') {
        let rest = rest.trim();
        if !rest.is_empty() {
            for ql in quicklinks {
                if !ql.keyword.is_empty() && ql.keyword.eq_ignore_ascii_case(kw) {
                    let url = resolve_url(&ql.url_template, rest);
                    return Some((ql, rest.to_string(), url));
                }
            }
        }
    } else {
        // Exact keyword match for direct (non-templated) custom quicklinks.
        for ql in quicklinks {
            if !ql.keyword.is_empty()
                && !ql.url_template.contains("{query}")
                && ql.keyword.eq_ignore_ascii_case(trimmed)
            {
                return Some((ql, String::new(), ql.url_template.clone()));
            }
        }
    }
    None
}

/// Fuzzy-searches quicklinks by name or keyword.
pub fn search_quicklinks<'a>(
    quicklinks: &'a [Quicklink],
    query: &str,
) -> Vec<(i32, usize, &'a Quicklink)> {
    let q = query.trim();
    if q.is_empty() {
        return quicklinks
            .iter()
            .enumerate()
            .map(|(i, ql)| (100, i, ql))
            .collect();
    }
    let mut hits: Vec<(i32, usize, &'a Quicklink)> = quicklinks
        .iter()
        .enumerate()
        .filter_map(|(i, ql)| {
            let kw = (!ql.keyword.is_empty() && ql.keyword.eq_ignore_ascii_case(q)).then_some(900);
            let score = kw
                .or_else(|| fuzzy_score(q, &ql.name))
                .or_else(|| fuzzy_score(q, &ql.keyword).map(|v| v + 40))?;
            Some((score, i, ql))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.cmp(&b.2.name)));
    hits
}

/// Detects direct URLs (`https://...`, `http://...`, `localhost:3000`, `github.com/rust-lang`)
/// while ignoring code/document filenames like `index.ts` or `notes.md`.
pub fn detect_direct_url(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() || s.contains(' ') {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if s.len() > 10 && s.contains('.') || lower.starts_with("http://localhost") {
            return Some(s.to_string());
        }
        return None;
    }
    if let Some(port) = lower.strip_prefix("localhost:") {
        let port_num = port.split('/').next().unwrap_or("");
        if !port_num.is_empty() && port_num.bytes().all(|b| b.is_ascii_digit()) {
            return Some(format!("http://{s}"));
        }
        return None;
    }
    // Reject Windows paths and leading dots.
    if s.contains('\\') || s.starts_with('.') || s.starts_with('/') {
        return None;
    }
    let host = s.split('/').next()?;
    let host_no_port = host.split(':').next()?;
    let (domain, tld) = host_no_port.rsplit_once('.')?;
    if domain.is_empty()
        || !domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return None;
    }
    const WEB_TLDS: &[&str] = &[
        "com", "org", "net", "io", "dev", "ai", "app", "co", "gg", "edu", "gov", "uk", "de", "nl",
        "fr", "jp", "ca", "au", "xyz", "me", "tv", "so", "sh", "cc", "fm", "ly", "to", "info",
        "tech", "cloud", "site", "online", "page",
    ];
    let tld_l = tld.to_ascii_lowercase();
    if WEB_TLDS.contains(&tld_l.as_str()) || (tld_l == "rs" && s.contains('/')) {
        return Some(format!("https://{s}"));
    }
    None
}

pub fn fallback_searches(query: &str) -> Vec<FallbackSearch> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let enc = percent_encode(q);
    vec![
        FallbackSearch {
            id: "fallback:google",
            title: "Search Google".into(),
            subtitle: "Web Search · Google".into(),
            url: Some(format!("https://www.google.com/search?q={enc}")),
            is_siri: false,
        },
        FallbackSearch {
            id: "fallback:github",
            title: "Search GitHub".into(),
            subtitle: "Web Search · GitHub".into(),
            url: Some(format!("https://github.com/search?q={enc}")),
            is_siri: false,
        },
        FallbackSearch {
            id: "fallback:siri",
            title: format!("Ask Siri: \"{q}\""),
            subtitle: "AI Assistant".into(),
            url: None,
            is_siri: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bangs_resolve_query_urls() {
        let qls = builtin_quicklinks();
        let (ql, q, url) = match_bang(&qls, "gh rust gpui").unwrap();
        assert_eq!(ql.keyword, "gh");
        assert_eq!(q, "rust gpui");
        assert_eq!(url, "https://github.com/search?q=rust%20gpui");
    }

    #[test]
    fn direct_url_detection_ignores_source_files() {
        assert_eq!(
            detect_direct_url("https://example.com/test").as_deref(),
            Some("https://example.com/test")
        );
        assert_eq!(
            detect_direct_url("github.com/rust-lang/rust").as_deref(),
            Some("https://github.com/rust-lang/rust")
        );
        assert_eq!(
            detect_direct_url("localhost:3000/api").as_deref(),
            Some("http://localhost:3000/api")
        );
        assert_eq!(detect_direct_url("index.ts"), None);
        assert_eq!(detect_direct_url("main.rs"), None);
        assert_eq!(
            detect_direct_url("docs.rs/gpui").as_deref(),
            Some("https://docs.rs/gpui")
        );
    }
}
