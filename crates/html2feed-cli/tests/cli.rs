use std::io::Write;
use std::process::{Command, Output, Stdio};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const RSS: &str = r#"<rss version="2.0"><channel><title>T</title><link>https://a.com/</link>
<item><title>One</title><link>https://a.com/1</link><pubDate>Fri, 20 Nov 2026 10:00:00 GMT</pubDate></item>
<item><title>Two</title><link>https://a.com/2</link><pubDate>Sat, 21 Nov 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#;

fn html2feed(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_html2feed"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rss.xml"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(RSS, "application/rss+xml"))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn success_prints_feed() {
    let server = server().await;
    let out = html2feed(&[&format!("{}/rss.xml", server.uri())], "");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.ends_with("}\n"));
    let feed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(feed["items"][0]["id"], "https://a.com/2");
    assert_eq!(feed["_html2feed"]["source"], "feed");
}

#[tokio::test]
async fn selector_matching_nothing_warns_or_fails() {
    let server = MockServer::start().await;
    let html = r#"<article><a href="/a">A</a></article>"#;
    Mock::given(method("GET"))
        .and(path("/blog"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(html, "text/html"))
        .mount(&server)
        .await;
    let url = format!("{}/blog", server.uri());
    // A field selector that matches nothing: the feed still comes out.
    let out = html2feed(&["-s", "article", "--date-selector", "time", &url], "");
    assert_eq!(out.status.code(), Some(0));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(
        stderr,
        "html2feed: warning: date selector \"time\" matched nothing inside any item\n"
    );
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(feed["items"][0]["title"], "A");
    // An item selector that matches nothing: an empty feed, and two warnings.
    let out = html2feed(&["--item-selector", ".nope", &url], "");
    assert_eq!(out.status.code(), Some(0));
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(feed["items"].as_array().unwrap().is_empty());
    let nope = "html2feed: warning: item selector \".nope\" matched nothing on the page\n";
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("{nope}html2feed: warning: feed has no items\n")
    );
    // With --fail-empty: no feed, and the selector warning still says why.
    let out = html2feed(&["--item-selector", ".nope", "--fail-empty", &url], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("{nope}html2feed: feed has no items\n")
    );
    // Field selectors need an item to search inside.
    let out = html2feed(&["--date-selector", "time", &url], "");
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn rss_format() {
    let server = server().await;
    let out = html2feed(
        &["--format", "rss", &format!("{}/rss.xml", server.uri())],
        "",
    );
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("<?xml"), "{stdout}");
    assert!(stdout.contains("<guid>https://a.com/2</guid>"), "{stdout}");
}

#[tokio::test]
async fn seen_from_stdin() {
    let server = server().await;
    let out = html2feed(
        &["--seen", "-", &format!("{}/rss.xml", server.uri())],
        "# seen ids\n\n  https://a.com/2  \n",
    );
    assert_eq!(out.status.code(), Some(0));
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let items = feed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "https://a.com/1");
}

fn seen_file(name: &str, contents: &str) -> std::path::PathBuf {
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&file, contents).unwrap();
    file
}

#[tokio::test]
async fn mark_seen_appends_new_ids() {
    let server = server().await;
    let url = format!("{}/rss.xml", server.uri());
    // No trailing newline: the appended id must not glue onto this line.
    let file = seen_file("mark_seen_appends.txt", "https://a.com/2");
    let args = ["--seen", file.to_str().unwrap(), "--mark-seen", &url];

    let out = html2feed(&args, "");
    assert_eq!(out.status.code(), Some(0));
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(feed["items"].as_array().unwrap().len(), 1);
    let marked = "https://a.com/2\nhttps://a.com/1\n";
    assert_eq!(std::fs::read_to_string(&file).unwrap(), marked);

    let out = html2feed(&args, "");
    assert_eq!(out.status.code(), Some(0));
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(feed["items"].as_array().unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), marked);
}

#[tokio::test]
async fn mark_seen_dedupes_batch() {
    let server = server().await;
    let dup = r#"<rss version="2.0"><channel><title>T</title><link>https://a.com/</link>
<item><title>One</title><link>https://a.com/1</link><guid>dup</guid></item>
<item><title>Again</title><link>https://a.com/1b</link><guid>dup</guid></item>
</channel></rss>"#;
    Mock::given(method("GET"))
        .and(path("/dup.xml"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(dup, "application/rss+xml"))
        .mount(&server)
        .await;
    let file = seen_file("mark_seen_dedupes.txt", "");
    let out = html2feed(
        &[
            "--seen",
            file.to_str().unwrap(),
            "--mark-seen",
            &format!("{}/dup.xml", server.uri()),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "dup\n");
}

#[tokio::test]
async fn output_writes_file() {
    let server = server().await;
    let file = seen_file("output_writes.json", "old");
    let out = html2feed(
        &[
            "-o",
            file.to_str().unwrap(),
            &format!("{}/rss.xml", server.uri()),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.ends_with("}\n"));
    let feed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(feed["items"][0]["id"], "https://a.com/2");
    // The temp file was renamed away, not left beside the feed.
    let strays = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("output_writes.json.") && n.ends_with(".tmp"))
        .count();
    assert_eq!(strays, 0);
}

#[tokio::test]
async fn output_failure_keeps_old_feed() {
    let server = server().await;
    // The fetch fails: the old feed stays.
    let file = seen_file("output_failure.json", "old");
    let out = html2feed(
        &[
            "-o",
            file.to_str().unwrap(),
            &format!("{}/missing", server.uri()),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
    // The write fails: nothing is marked seen, since nothing was delivered.
    let seen = seen_file("output_failure_seen.txt", "");
    let out = html2feed(
        &[
            "-o",
            "/no/such/dir/feed.json",
            "--seen",
            seen.to_str().unwrap(),
            "--mark-seen",
            &format!("{}/rss.xml", server.uri()),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with("html2feed: writing --output /no/such/dir/feed.json: "),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), "");
}

#[tokio::test]
async fn fail_empty() {
    let server = server().await;
    let url = format!("{}/rss.xml", server.uri());
    // An empty source: the old feed stays and nothing is marked seen.
    let file = seen_file("fail_empty.json", "old");
    let seen = seen_file("fail_empty_seen.txt", "");
    let out = html2feed(
        &[
            "--fail-empty",
            "--include",
            "https://nope.example/**",
            "-o",
            file.to_str().unwrap(),
            "--seen",
            seen.to_str().unwrap(),
            "--mark-seen",
            &url,
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "html2feed: feed has no items\n"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), "");
    // Nothing new is not an empty source: silent success.
    let seen = seen_file(
        "fail_empty_all_seen.txt",
        "https://a.com/1\nhttps://a.com/2\n",
    );
    let out = html2feed(
        &["--fail-empty", "--seen", seen.to_str().unwrap(), &url],
        "",
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let feed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(feed["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn runtime_error_exits_1() {
    let server = server().await;
    let out = html2feed(&[&format!("{}/missing", server.uri())], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with("html2feed: fetching "), "{stderr}");
    assert!(stderr.contains("HTTP 404"), "{stderr}");

    let out = html2feed(&["--seen", "/no/such/file", "https://a.com/"], "");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn usage_error_exits_2() {
    assert_eq!(html2feed(&[], "").status.code(), Some(2));
    assert_eq!(
        html2feed(&["--mark-seen", "https://a.com/"], "")
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        html2feed(&["--seen", "-", "--mark-seen", "https://a.com/"], "")
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        html2feed(&["--limit", "x", "https://a.com/"], "")
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        html2feed(&["--format", "xml", "https://a.com/"], "")
            .status
            .code(),
        Some(2)
    );
}
