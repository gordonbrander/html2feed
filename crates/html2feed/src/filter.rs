use url::Url;

/// Resolve `href` against `base` into an item id. Only http(s). The fragment is dropped and the query kept.
pub fn canonical_url(href: &str, base: &Url) -> Option<String> {
    let mut url = base.join(href.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    Some(url.into())
}

/// Origin + path (no query or fragment), with a leading `www.` dropped from the
/// host. Patterns are matched against this.
pub fn match_key(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    format!("{}://{host}{port}{}", url.scheme(), url.path())
}

fn strip_www(pattern: &str) -> String {
    match pattern.split_once("://www.") {
        Some((scheme, rest)) if !scheme.contains('/') => format!("{scheme}://{rest}"),
        _ => pattern.to_string(),
    }
}

enum Tok<'a> {
    Lit(&'a str),
    Star,
    DoubleStar,
}

fn tokenize(pattern: &str) -> Vec<Tok<'_>> {
    let mut toks = Vec::new();
    let mut rest = pattern;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("**") {
            toks.push(Tok::DoubleStar);
            rest = r;
        } else if let Some(r) = rest.strip_prefix('*') {
            toks.push(Tok::Star);
            rest = r;
        } else {
            let end = rest.find('*').unwrap_or(rest.len());
            toks.push(Tok::Lit(&rest[..end]));
            rest = &rest[end..];
        }
    }
    toks
}

/// True if `text` matches the glob `pattern`.
///
/// - Patterns match the whole text.
/// - `*` matches within one path segment. It does not match `/`.
/// - `**` matches across segments.
/// - All other characters are literal. So a pattern with no wildcard must match exactly.
///
/// [`Filter`] matches patterns against [`match_key`]: origin + path, no query, leading `www.` ignored.
///
/// ```
/// use html2feed::glob_match;
/// assert!(glob_match("https://example.com/blog/*", "https://example.com/blog/post"));
/// assert!(!glob_match("https://example.com/blog/*", "https://example.com/blog/a/b"));
/// assert!(glob_match("https://example.com/blog/**", "https://example.com/blog/a/b"));
/// ```
pub fn glob_match(pattern: &str, text: &str) -> bool {
    // ponytail: exponential on patterns like **a**a**a. Memoize on (token, pos) if that shows up.
    fn go(toks: &[Tok], text: &str) -> bool {
        match toks.split_first() {
            None => text.is_empty(),
            Some((Tok::Lit(lit), rest)) => text.strip_prefix(lit).is_some_and(|t| go(rest, t)),
            Some((star, rest)) => {
                let max = match star {
                    Tok::Star => text.find('/').unwrap_or(text.len()),
                    _ => text.len(),
                };
                (0..=max)
                    .filter(|&i| text.is_char_boundary(i))
                    .any(|i| go(rest, &text[i..]))
            }
        }
    }
    go(&tokenize(pattern), text)
}

/// Which item URLs to keep. Exclude wins over include. With no include, only `same_host` is kept, if set.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Keep URLs that match one of these globs.
    pub include: Vec<String>,
    /// Drop URLs that match one of these globs.
    pub exclude: Vec<String>,
    /// If `include` is empty, keep only this host.
    pub same_host: Option<String>,
}

impl Filter {
    /// Make a filter. A leading `www.` in patterns and host is ignored.
    pub fn new(include: &[String], exclude: &[String], same_host: Option<&str>) -> Self {
        Filter {
            include: include.iter().map(|p| strip_www(p)).collect(),
            exclude: exclude.iter().map(|p| strip_www(p)).collect(),
            same_host: same_host.map(|h| h.strip_prefix("www.").unwrap_or(h).to_string()),
        }
    }

    /// True if `url` passes the filter.
    pub fn keep(&self, url: &Url) -> bool {
        let key = match_key(url);
        if self.exclude.iter().any(|p| glob_match(p, &key)) {
            return false;
        }
        if !self.include.is_empty() {
            return self.include.iter().any(|p| glob_match(p, &key));
        }
        match &self.same_host {
            Some(h) => {
                let host = url.host_str().unwrap_or("");
                host.strip_prefix("www.").unwrap_or(host) == h
            }
            None => true,
        }
    }

    /// `keep` for a URL string. Unparseable URLs are dropped.
    pub fn keep_str(&self, url: &str) -> bool {
        Url::parse(url).is_ok_and(|u| self.keep(&u))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_table() {
        let cases = [
            ("https://a.com/blog/*", "https://a.com/blog/post", true),
            (
                "https://a.com/blog/*",
                "https://a.com/blog/2024/post",
                false,
            ),
            (
                "https://a.com/blog/**",
                "https://a.com/blog/2024/post",
                true,
            ),
            (
                "https://a.com/*/research/**",
                "https://a.com/en/research/x/y",
                true,
            ),
            (
                "https://a.com/*/research/**",
                "https://a.com/en/us/research/x",
                false,
            ),
            ("https://a.com/blog", "https://a.com/blog", true),
            ("https://a.com/blog", "https://a.com/blog/", false),
            ("https://a.com/blog/*", "https://a.com/blog/", true),
        ];
        for (p, t, want) in cases {
            assert_eq!(glob_match(p, t), want, "{p} vs {t}");
        }
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn filter_www_both_sides() {
        let f = Filter::new(&strs(&["https://www.a.com/x/*"]), &[], None);
        assert!(f.keep(&u("https://a.com/x/y")));
        assert!(f.keep(&u("https://www.a.com/x/y")));
        let f = Filter::new(&[], &[], Some("www.a.com"));
        assert!(f.keep(&u("https://a.com/z")));
        let f = Filter::new(&[], &[], Some("a.com"));
        assert!(f.keep(&u("https://www.a.com/z")));
    }

    #[test]
    fn filter_rules() {
        let f = Filter::new(
            &strs(&["https://a.com/blog/**"]),
            &strs(&["https://a.com/blog/tag/**"]),
            Some("a.com"),
        );
        assert!(f.keep(&u("https://a.com/blog/post?x=1")));
        assert!(!f.keep(&u("https://a.com/blog/tag/rust")), "exclude wins");
        assert!(!f.keep(&u("https://a.com/about")), "include with no match");
        let f = Filter::new(&[], &[], Some("a.com"));
        assert!(f.keep(&u("https://a.com/about")));
        assert!(!f.keep(&u("https://b.com/about")), "same-host default");
        assert!(Filter::default().keep(&u("https://b.com/")));
    }

    #[test]
    fn canonical() {
        let base = u("https://a.com/blog/");
        assert_eq!(
            canonical_url("post?x=1#top", &base).as_deref(),
            Some("https://a.com/blog/post?x=1")
        );
        assert_eq!(
            canonical_url("/about", &base).as_deref(),
            Some("https://a.com/about")
        );
        assert_eq!(canonical_url("mailto:x@a.com", &base), None);
        assert_eq!(canonical_url("javascript:void(0)", &base), None);
    }
}
