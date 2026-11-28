use crate::Error;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use std::io::Read;
use std::time::Duration;
use url::Url;

const MAX_BODY: usize = 20 * 1024 * 1024;

/// A reqwest client with browser headers, 30s timeout, default redirect policy (10).
pub fn client() -> reqwest::Client {
    let mut h = HeaderMap::new();
    h.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36",
        ),
    );
    h.insert(
        ACCEPT,
        HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
    );
    h.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));
    reqwest::Client::builder()
        .default_headers(h)
        .timeout(Duration::from_secs(30))
        .build()
        .expect("static client config")
}

/// GET `url` → (final URL after redirects, Content-Type, body). Non-2xx is an
/// error; bodies over 20 MiB are refused; gzip files (`.xml.gz`) are unpacked.
pub async fn get(
    client: &reqwest::Client,
    url: &Url,
) -> Result<(Url, Option<String>, Vec<u8>), Error> {
    let http = |source| Error::Http {
        url: url.to_string(),
        source,
    };
    let too_large = || Error::TooLarge {
        url: url.to_string(),
    };
    let mut res = client.get(url.clone()).send().await.map_err(http)?;
    if !res.status().is_success() {
        return Err(Error::Status {
            url: url.to_string(),
            status: res.status().as_u16(),
        });
    }
    let final_url = res.url().clone();
    let content_type = res
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(http)? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    if body.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&body[..])
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|e| Error::Sitemap {
                url: url.to_string(),
                message: format!("gunzip: {e}"),
            })?;
        if out.len() > MAX_BODY {
            return Err(too_large());
        }
        body = out;
    }
    Ok((final_url, content_type, body))
}

/// Decode HTML by the Content-Type charset, else UTF-8 (lossy).
pub fn decode_html(content_type: Option<&str>, body: &[u8]) -> String {
    // ponytail: ignores <meta charset>; sniff the first 1 KiB for it if non-UTF-8 sites without a header charset show up.
    let enc = content_type
        .and_then(|c| c.split(';').find_map(|p| p.trim().strip_prefix("charset=")))
        .and_then(|l| encoding_rs::Encoding::for_label(l.trim_matches('"').as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    enc.decode(body).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_by_charset() {
        assert_eq!(
            decode_html(Some("text/html; charset=ISO-8859-1"), b"caf\xe9"),
            "café"
        );
        assert_eq!(decode_html(None, "café".as_bytes()), "café");
    }
}
