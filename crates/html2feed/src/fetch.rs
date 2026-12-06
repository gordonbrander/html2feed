use crate::{CacheValidators, Error};
use reqwest::StatusCode;
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, USER_AGENT,
};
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

/// GET `url`. Returns final URL, Content-Type and body. Fails on non-2xx or bodies over 20 MiB. Unpacks `.xml.gz`.
pub async fn get(
    client: &reqwest::Client,
    url: &Url,
) -> Result<(Url, Option<String>, Vec<u8>), Error> {
    let (final_url, content_type, body, _) =
        get_with(client, url, &CacheValidators::default()).await?;
    Ok((final_url, content_type, body))
}

/// [`get`], made conditional by `cache_validators`, and returning the response's
/// own. A 304 is [`Error::NotModified`].
pub async fn get_with(
    client: &reqwest::Client,
    url: &Url,
    cache_validators: &CacheValidators,
) -> Result<(Url, Option<String>, Vec<u8>, CacheValidators), Error> {
    let http = |source| Error::Http {
        url: url.to_string(),
        source,
    };
    let too_large = || Error::TooLarge {
        url: url.to_string(),
    };
    let mut req = client.get(url.clone());
    if let Some(v) = &cache_validators.etag {
        req = req.header(IF_NONE_MATCH, v);
    }
    if let Some(v) = &cache_validators.last_modified {
        req = req.header(IF_MODIFIED_SINCE, v);
    }
    let mut res = req.send().await.map_err(http)?;
    if res.status() == StatusCode::NOT_MODIFIED {
        return Err(Error::NotModified {
            url: url.to_string(),
        });
    }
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
    let header = |name| {
        res.headers()
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
            .map(String::from)
    };
    let returned = CacheValidators {
        etag: header(ETAG),
        last_modified: header(LAST_MODIFIED),
    };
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
    Ok((final_url, content_type, body, returned))
}

/// Decode HTML by the Content-Type charset, else UTF-8 (lossy).
pub fn decode_html(content_type: Option<&str>, body: &[u8]) -> String {
    // ponytail: ignores <meta charset>. Sniff the first 1 KiB for it if non-UTF-8 sites without a header charset show up.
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
