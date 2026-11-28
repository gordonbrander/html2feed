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
