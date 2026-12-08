use reqwest::header::{HeaderMap, CONTENT_DISPOSITION, CONTENT_RANGE, ETAG, LAST_MODIFIED, RANGE};
use reqwest::{Client, StatusCode};

use crate::error::{EngineError, Result};

/// O que o servidor revelou sobre o arquivo antes do download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteInfo {
    pub size: Option<u64>,
    pub resumable: bool,
    pub file_name: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl RemoteInfo {
    /// Valor para `If-Range`: ETag forte (fracos são proibidos ali) ou Last-Modified.
    pub fn if_range_validator(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|e| !e.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }
}

/// Pede só o primeiro byte: um `206` prova que o servidor aceita trechos.
/// `extra` leva os cabeçalhos do navegador (cookies, página de origem), se houver.
pub async fn probe(client: &Client, url: &str, extra: &HeaderMap) -> Result<RemoteInfo> {
    let resp = client
        .get(url)
        .headers(extra.clone())
        .header(RANGE, "bytes=0-0")
        .send()
        .await?;
    let status = resp.status();
    let empty_file = status == StatusCode::RANGE_NOT_SATISFIABLE;
    if !status.is_success() && !empty_file {
        return Err(EngineError::Status(status.as_u16()));
    }
    let headers = resp.headers();

    let (size, resumable) = if empty_file {
        (Some(0), false)
    } else if status == StatusCode::PARTIAL_CONTENT {
        let size = header_text(headers, CONTENT_RANGE.as_str()).and_then(total_from_content_range);
        (size, size.is_some())
    } else {
        (resp.content_length(), false)
    };
    let file_name = header_text(headers, CONTENT_DISPOSITION.as_str())
        .and_then(filename_from_disposition)
        .or_else(|| filename_from_url(resp.url()))
        .unwrap_or_else(|| "download".to_string());

    Ok(RemoteInfo {
        size,
        resumable,
        file_name,
        etag: header_text(headers, ETAG.as_str()).map(str::to_string),
        last_modified: header_text(headers, LAST_MODIFIED.as_str()).map(str::to_string),
    })
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// `bytes 0-0/12345` → `12345`.
fn total_from_content_range(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

fn filename_from_disposition(value: &str) -> Option<String> {
    let mut plain = None;
    for param in value.split(';').map(str::trim) {
        if let Some(encoded) = param.strip_prefix("filename*=") {
            let encoded = encoded.split_once("''").map_or(encoded, |(_, v)| v);
            let decoded = percent_decode(encoded.trim_matches('"'));
            if !decoded.is_empty() {
                return Some(decoded);
            }
        } else if let Some(name) = param.strip_prefix("filename=") {
            plain = Some(name.trim_matches('"').to_string());
        }
    }
    plain.filter(|n| !n.is_empty())
}

fn filename_from_url(url: &reqwest::Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    Some(percent_decode(last)).filter(|n| !n.is_empty())
}

pub(crate) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_total_from_content_range() {
        assert_eq!(total_from_content_range("bytes 0-0/12345"), Some(12345));
        assert_eq!(total_from_content_range("bytes 0-0/*"), None);
    }

    #[test]
    fn prefers_utf8_filename_from_disposition() {
        let v = "attachment; filename=\"a.zip\"; filename*=UTF-8''v%C3%ADdeo%20novo.mp4";
        assert_eq!(
            filename_from_disposition(v).as_deref(),
            Some("vídeo novo.mp4")
        );
        assert_eq!(
            filename_from_disposition("inline; filename=b.pdf").as_deref(),
            Some("b.pdf")
        );
        assert_eq!(filename_from_disposition("inline"), None);
    }

    #[test]
    fn if_range_prefers_strong_etag_and_skips_weak_ones() {
        let info = |etag: Option<&str>, lm: Option<&str>| RemoteInfo {
            size: Some(1),
            resumable: true,
            file_name: "a".into(),
            etag: etag.map(Into::into),
            last_modified: lm.map(Into::into),
        };
        let lm = "Wed, 21 Oct 2026 07:28:00 GMT";
        assert_eq!(
            info(Some("\"x\""), Some(lm)).if_range_validator(),
            Some("\"x\"")
        );
        assert_eq!(
            info(Some("W/\"x\""), Some(lm)).if_range_validator(),
            Some(lm)
        );
        assert_eq!(info(None, None).if_range_validator(), None);
    }

    #[test]
    fn falls_back_to_last_url_segment() {
        let url = reqwest::Url::parse("https://x.com/pasta/meu%20arquivo.iso?t=1").unwrap();
        assert_eq!(filename_from_url(&url).as_deref(), Some("meu arquivo.iso"));
    }
}
