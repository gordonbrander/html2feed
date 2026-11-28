/// What a fetched body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An HTML page.
    Html,
    /// A sitemap. Either a `<urlset>` or a `<sitemapindex>`.
    Sitemap,
    /// RSS, Atom or JSON Feed, or something feed-rs will reject.
    Feed,
}

/// Decide what a body is from its Content-Type and first 4 KiB.
pub fn classify(content_type: Option<&str>, body: &[u8]) -> Kind {
    let mime = content_type
        .and_then(|c| c.split(';').next())
        .map(|m| m.trim().to_ascii_lowercase());
    if matches!(mime.as_deref(), Some("text/html" | "application/xhtml+xml")) {
        return Kind::Html;
    }
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let start = body
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(body.len());
    let head = &body[start..body.len().min(start + 4096)];
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    if head.contains("<urlset") || head.contains("<sitemapindex") {
        return Kind::Sitemap;
    }
    let feed_at = ["<rss", "<feed", "<rdf"]
        .iter()
        .filter_map(|t| head.find(t))
        .min()
        .unwrap_or(usize::MAX);
    if head.starts_with("<!doctype html") || head.find("<html").is_some_and(|i| i < feed_at) {
        return Kind::Html;
    }
    Kind::Feed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn fixtures() {
        for (name, kind) in [
            ("rss2.xml", Kind::Feed),
            ("atom.xml", Kind::Feed),
            ("feed.json", Kind::Feed),
            ("alternate.html", Kind::Html),
            ("listing.html", Kind::Html),
            ("sitemap.xml", Kind::Sitemap),
            ("sitemap-index.xml", Kind::Sitemap),
        ] {
            assert_eq!(classify(None, &fixture(name)), kind, "{name}");
        }
    }

    #[test]
    fn content_type_vs_sniffing() {
        assert_eq!(
            classify(Some("text/plain"), &fixture("listing.html")),
            Kind::Html
        );
        assert_eq!(
            classify(Some("text/xml"), &fixture("sitemap.xml")),
            Kind::Sitemap
        );
        assert_eq!(
            classify(Some("application/octet-stream"), &fixture("rss2.xml")),
            Kind::Feed
        );
        assert_eq!(
            classify(Some("text/html; charset=utf-8"), &fixture("rss2.xml")),
            Kind::Html
        );
        assert_eq!(
            classify(None, b"\xEF\xBB\xBF  <html><body></body></html>"),
            Kind::Html
        );
    }
}
