use html2feed::{CacheValidators, Error, Feed, Options, Selectors, SourceKind, client, feed_for};
use std::io::Write;
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// A text fixture with `https://example.com` pointed at the mock server.
fn local(name: &str, server: &MockServer) -> Vec<u8> {
    String::from_utf8(fixture(name))
        .unwrap()
        .replace("https://example.com", &server.uri())
        .into_bytes()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

async fn serve(server: &MockServer, at: &str, body: Vec<u8>, content_type: &str) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, content_type))
        .mount(server)
        .await;
}

async fn serve_once(server: &MockServer, at: &str, body: Vec<u8>, times: u64) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/xml"))
        .expect(times)
        .mount(server)
        .await;
}

async fn run(server: &MockServer, at: &str, opts: &Options) -> Result<Feed, Error> {
    run_warn(server, at, opts).await.map(|(feed, _)| feed)
}

async fn run_warn(
    server: &MockServer,
    at: &str,
    opts: &Options,
) -> Result<(Feed, Vec<String>), Error> {
    feed_for(&client(), &format!("{}{at}", server.uri()), opts).await
}

fn item_selector(css: &str) -> Selectors {
    Selectors {
        item: Some(css.into()),
        ..Selectors::default()
    }
}

fn ids(feed: &Feed) -> Vec<String> {
    feed.items.iter().map(|i| i.id.clone()).collect()
}

#[tokio::test]
async fn feed_url_is_returned_as_feed() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    let feed = run(&server, "/rss.xml", &Options::default()).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Feed);
    assert_eq!(feed.title, "Example Blog");
    // dated newest first, undated last
    assert_eq!(
        ids(&feed),
        ["https://blog.example.com/posts/2", "post-1", "post-3"]
    );
}

#[tokio::test]
async fn include_exclude_filter_a_real_feed() {
    let server = MockServer::start().await;
    serve(&server, "/rss.xml", fixture("rss2.xml"), "text/xml").await;
    let opts = Options {
        exclude: vec!["https://blog.example.com/misc/**".into()],
        ..Options::default()
    };
    let feed = run(&server, "/rss.xml", &opts).await.unwrap();
    assert_eq!(ids(&feed), ["https://blog.example.com/posts/2", "post-1"]);
    let opts = Options {
        include: vec!["https://blog.example.com/misc/*".into()],
        ..Options::default()
    };
    let feed = run(&server, "/rss.xml", &opts).await.unwrap();
    assert_eq!(ids(&feed), ["post-3"]);
}

#[tokio::test]
async fn html_with_alternate_is_discovered() {
    let server = MockServer::start().await;
    serve(&server, "/blog", fixture("alternate.html"), "text/html").await;
    serve(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    let feed = run(&server, "/blog", &Options::default()).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Discovered);
    assert_eq!(feed.source.source_url, format!("{}/rss.xml", server.uri()));
    assert_eq!(feed.items.len(), 3);
}

const ETAG: &str = "\"v1\"";
const LAST_MODIFIED: &str = "Sat, 05 Dec 2026 15:32:42 GMT";

/// Serve `body` at `at` with an ETag and a Last-Modified.
async fn serve_validated(server: &MockServer, at: &str, body: Vec<u8>, content_type: &str) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(body, content_type)
                .insert_header("etag", ETAG)
                .insert_header("last-modified", LAST_MODIFIED),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn feed_response_validators_are_returned() {
    let server = MockServer::start().await;
    serve_validated(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    let feed = run(&server, "/rss.xml", &Options::default()).await.unwrap();
    assert_eq!(
        feed.source.cache_validators,
        CacheValidators {
            etag: Some(ETAG.into()),
            last_modified: Some(LAST_MODIFIED.into()),
        }
    );
}

#[tokio::test]
async fn matching_etag_is_not_modified() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rss.xml"))
        .and(header("if-none-match", ETAG))
        // wiremock splits header values on commas, and a date has one.
        .and(header_exists("if-modified-since"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let opts = Options {
        cache_validators: CacheValidators {
            etag: Some(ETAG.into()),
            last_modified: Some(LAST_MODIFIED.into()),
        },
        ..Options::default()
    };
    let err = run(&server, "/rss.xml", &opts).await.unwrap_err();
    assert!(matches!(err, Error::NotModified { .. }), "{err}");
}

#[tokio::test]
async fn discovered_feed_has_no_validators() {
    let server = MockServer::start().await;
    serve_validated(&server, "/blog", fixture("alternate.html"), "text/html").await;
    serve_validated(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    let feed = run(&server, "/blog", &Options::default()).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Discovered);
    assert!(
        feed.source.cache_validators.is_empty(),
        "a page's validators say nothing of its feed"
    );
}

#[tokio::test]
async fn selectors_ignored_by_a_real_feed_warn() {
    let server = MockServer::start().await;
    serve(&server, "/blog", fixture("alternate.html"), "text/html").await;
    serve(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    let opts = Options {
        selectors: item_selector(".nope"),
        ..Options::default()
    };
    let (feed, warnings) = run_warn(&server, "/blog", &opts).await.unwrap();
    assert_eq!(feed.items.len(), 3);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("selectors ignored"), "{warnings:?}");
    let (_, warnings) = run_warn(&server, "/blog", &Options::default())
        .await
        .unwrap();
    assert!(warnings.is_empty());
}

#[tokio::test]
async fn broken_discovered_feed_is_an_error() {
    let server = MockServer::start().await;
    serve(&server, "/blog", fixture("alternate.html"), "text/html").await;
    let err = run(&server, "/blog", &Options::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Status { status: 404, .. }), "{err}");
}

#[tokio::test]
async fn force_scrape_ignores_the_feed() {
    let server = MockServer::start().await;
    serve(&server, "/blog", fixture("alternate.html"), "text/html").await;
    let opts = Options {
        force_scrape: true,
        ..Options::default()
    };
    let feed = run(&server, "/blog", &opts).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Scrape);
    assert_eq!(feed.title, "Alt Blog");
    let base = server.uri();
    assert_eq!(
        ids(&feed),
        [format!("{base}/posts/1"), format!("{base}/posts/2")]
    );
}

#[tokio::test]
async fn scrape_with_selector_dated_from_robots_sitemap() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/research",
        local("listing.html", &server),
        "text/html; charset=utf-8",
    )
    .await;
    serve(&server, "/robots.txt", fixture("robots.txt"), "text/plain").await;
    let gz = gzip(&local("sitemap.xml", &server));
    serve(&server, "/sitemap.xml.gz", gz, "application/gzip").await;
    let opts = Options {
        selectors: item_selector(".card"),
        ..Options::default()
    };
    let feed = run(&server, "/research", &opts).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Scrape);
    assert_eq!(feed.title, "Research \\ Example");
    let base = server.uri();
    assert_eq!(
        ids(&feed),
        [
            format!("{base}/research/gamma?lang=en"),
            format!("{base}/research/beta"),
            format!("{base}/research/alpha"),
        ]
    );
    let dates: Vec<String> = feed
        .items
        .iter()
        .map(|i| i.date_published.unwrap().to_string())
        .collect();
    assert_eq!(
        dates,
        [
            "2026-11-14T00:00:00Z",
            "2026-11-12T09:30:00Z",
            "2026-11-10T00:00:00Z"
        ]
    );
    assert_eq!(
        feed.items[0].title.as_deref(),
        Some("Gamma"),
        "scraped title kept"
    );
}

#[tokio::test]
async fn scrape_include_exclude() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/research",
        local("listing.html", &server),
        "text/html",
    )
    .await;
    let base = server.uri();
    let opts = Options {
        include: vec![format!("{base}/research/*")],
        exclude: vec![format!("{base}/research/beta")],
        ..Options::default()
    };
    let feed = run(&server, "/research", &opts).await.unwrap();
    assert_eq!(
        ids(&feed),
        [
            format!("{base}/research/alpha"),
            format!("{base}/research/gamma?lang=en")
        ]
    );
}

#[tokio::test]
async fn selector_matching_nothing_warns() {
    let server = MockServer::start().await;
    serve(&server, "/research", fixture("listing.html"), "text/html").await;
    let selector_warning = r#"item selector ".nope" matched nothing on the page"#;
    let opts = Options {
        selectors: item_selector(".nope"),
        ..Options::default()
    };
    let (feed, warnings) = run_warn(&server, "/research", &opts).await.unwrap();
    assert!(feed.items.is_empty());
    assert_eq!(warnings, [selector_warning, "feed has no items"]);

    // With `fail_empty` the same run is an error, and still says why.
    let opts = Options {
        fail_empty: true,
        ..opts
    };
    let err = run(&server, "/research", &opts).await.unwrap_err();
    assert!(
        matches!(&err, Error::Empty(w) if w == &[selector_warning]),
        "{err:?}"
    );
}

#[tokio::test]
async fn empty_is_judged_before_seen() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/rss.xml",
        fixture("rss2.xml"),
        "application/rss+xml",
    )
    .await;
    serve(
        &server,
        "/sitemap.xml",
        fixture("sitemap.xml"),
        "application/xml",
    )
    .await;
    let opts = Options {
        include: vec![
            "https://example.com/**".into(),
            "https://blog.example.com/**".into(),
        ],
        fail_empty: true,
        ..Options::default()
    };
    // Everything already seen is not an empty source: no error, no warning.
    for at in ["/rss.xml", "/sitemap.xml"] {
        let all = run(&server, at, &opts).await.unwrap();
        assert!(!all.items.is_empty(), "{at}");
        let seen = Options {
            seen: all.items.into_iter().map(|i| i.id).collect(),
            ..opts.clone()
        };
        let (feed, warnings) = run_warn(&server, at, &seen).await.unwrap();
        assert!(feed.items.is_empty(), "{at}");
        assert!(warnings.is_empty(), "{at}: {warnings:?}");
    }
    // A filter that keeps nothing is.
    let none = Options {
        include: vec!["https://nope.example/**".into()],
        ..opts
    };
    for at in ["/rss.xml", "/sitemap.xml"] {
        let err = run(&server, at, &none).await.unwrap_err();
        assert!(matches!(err, Error::Empty(_)), "{at}: {err:?}");
    }
}

#[tokio::test]
async fn gzipped_sitemap_url() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/sitemap.xml.gz",
        fixture("sitemap.xml.gz"),
        "application/gzip",
    )
    .await;
    let opts = Options {
        include: vec!["https://example.com/**".into()],
        seen: ["https://example.com/about".to_string()].into(),
        ..Options::default()
    };
    let feed = run(&server, "/sitemap.xml.gz", &opts).await.unwrap();
    assert_eq!(feed.source.source, SourceKind::Sitemap);
    assert_eq!(
        ids(&feed),
        [
            "https://example.com/research/gamma?lang=en",
            "https://example.com/research/beta/",
            "https://example.com/research/alpha",
        ]
    );
    assert_eq!(
        feed.items[0].title.as_deref(),
        Some("Gamma, the news title")
    );
}

const NEW_CHILD: &str = r#"<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>/a</loc><lastmod>2026-11-15</lastmod></url>
  <url><loc>/b</loc><lastmod>2026-11-14</lastmod></url>
  <url><loc>/c</loc><lastmod>2026-11-13</lastmod></url>
</urlset>"#;

#[tokio::test]
async fn sitemap_index_with_cycle_terminates() {
    let server = MockServer::start().await;
    serve_once(
        &server,
        "/sitemap-index.xml",
        fixture("sitemap-index.xml"),
        1,
    )
    .await;
    serve_once(&server, "/sitemap-new.xml", NEW_CHILD.into(), 1).await;
    let old = r#"<sitemapindex><sitemap><loc>/sitemap-index.xml</loc></sitemap><sitemap><loc>/sitemap-older.xml</loc></sitemap></sitemapindex>"#;
    serve_once(&server, "/sitemap-old.xml", old.into(), 1).await;
    let older = r#"<urlset><url><loc>/z</loc><lastmod>2020-01-01</lastmod></url><url><loc>/a</loc></url></urlset>"#;
    serve_once(&server, "/sitemap-older.xml", older.into(), 1).await;
    let feed = run(&server, "/sitemap-index.xml", &Options::default())
        .await
        .unwrap();
    assert_eq!(feed.source.source, SourceKind::Sitemap);
    assert_eq!(feed.home_page_url.as_deref(), Some(server.uri().as_str()));
    let base = server.uri();
    let want: Vec<String> = ["/a", "/b", "/c", "/z"]
        .iter()
        .map(|p| format!("{base}{p}"))
        .collect();
    assert_eq!(ids(&feed), want);
}

#[tokio::test]
async fn dated_index_stops_before_older_child() {
    let server = MockServer::start().await;
    serve_once(
        &server,
        "/sitemap-index.xml",
        fixture("sitemap-index.xml"),
        1,
    )
    .await;
    serve_once(&server, "/sitemap-new.xml", NEW_CHILD.into(), 1).await;
    serve_once(&server, "/sitemap-old.xml", NEW_CHILD.into(), 0).await;
    let opts = Options {
        limit: 2,
        ..Options::default()
    };
    let feed = run(&server, "/sitemap-index.xml", &opts).await.unwrap();
    let base = server.uri();
    assert_eq!(ids(&feed), [format!("{base}/a"), format!("{base}/b")]);
}

#[tokio::test]
async fn undated_index_reads_every_child() {
    let server = MockServer::start().await;
    let index = r#"<sitemapindex><sitemap><loc>/one.xml</loc></sitemap><sitemap><loc>/two.xml</loc></sitemap></sitemapindex>"#;
    serve_once(&server, "/index.xml", index.into(), 1).await;
    serve_once(&server, "/one.xml", NEW_CHILD.into(), 1).await;
    let two = r#"<urlset><url><loc>/new</loc><lastmod>2026-11-20</lastmod></url></urlset>"#;
    serve_once(&server, "/two.xml", two.into(), 1).await;
    let opts = Options {
        limit: 1,
        ..Options::default()
    };
    let feed = run(&server, "/index.xml", &opts).await.unwrap();
    assert_eq!(ids(&feed), [format!("{}/new", server.uri())]);
}

#[tokio::test]
async fn not_found_is_status_error() {
    let server = MockServer::start().await;
    let err = run(&server, "/missing", &Options::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Status { status: 404, .. }));
    assert!(err.to_string().contains("/missing"), "{err}");
}

#[tokio::test]
async fn bad_input_fails_before_fetching() {
    let opts = Options {
        selectors: item_selector("[["),
        ..Options::default()
    };
    let err = feed_for(&client(), "https://example.invalid/", &opts)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidSelector { .. }));
    let err = feed_for(&client(), "ftp://x/", &Options::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidUrl(_)));
}

/// Live smoke, run by hand: `cargo test -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_anthropic_research() {
    let opts = Options {
        include: vec!["https://www.anthropic.com/research/**".into()],
        exclude: vec!["https://www.anthropic.com/research/team/**".into()],
        ..Options::default()
    };
    let (feed, _) = feed_for(&client(), "https://www.anthropic.com/research", &opts)
        .await
        .unwrap();
    assert!(feed.items.len() >= 5, "{feed:#?}");
}

#[tokio::test]
#[ignore]
async fn live_rss_blog() {
    let (feed, _) = feed_for(
        &client(),
        "https://blog.rust-lang.org/feed.xml",
        &Options::default(),
    )
    .await
    .unwrap();
    assert_eq!(feed.source.source, SourceKind::Feed);
    assert!(!feed.items.is_empty());
}
