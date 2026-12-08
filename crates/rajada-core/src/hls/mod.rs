//! Vídeos HLS (`.m3u8`): baixa um vídeo gravado ou grava uma live, juntando os
//! pedaços na ordem num arquivo só (`.ts`, ou `.mp4` quando os pedaços já são MP4).
//!
//! Conteúdo protegido (DRM ou chave de criptografia) é recusado: o Rajada não
//! contorna proteção nenhuma.

mod playlist;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{stream, StreamExt, TryStreamExt};
use reqwest::header::{HeaderMap, AUTHORIZATION, CONTENT_LENGTH, COOKIE, RANGE};
use reqwest::{Client, StatusCode};
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio_util::sync::CancellationToken;
use url::Url;

pub use playlist::{
    choose, is_hls_url, name_from_url, parse, MediaPlaylist, MediaSegment, Playlist, Quality,
    Variant,
};

use crate::engine::throttle;
use crate::error::{EngineError, Result};
use crate::progress::Progress;
use crate::rate::RateLimiter;
use crate::remux;
use crate::target::{self, sanitize_file_name, Target};

const MAX_RETRIES: u32 = 5;
/// Maior lista aceita: uma `.m3u8` de verdade tem poucos KB.
const MAX_PLAYLIST_BYTES: usize = 4 * 1024 * 1024;
/// Maior pedaço aceito (10 s de 4K com folga); protege a memória de um servidor ruim.
const MAX_SEGMENT_BYTES: usize = 128 * 1024 * 1024;
/// Uma live sem pedaço novo por tantas durações de pedaço é considerada encerrada.
const LIVE_IDLE_TARGETS: f64 = 6.0;
/// Falhas seguidas ao recarregar a lista de uma live antes de encerrar a gravação.
const MAX_RELOAD_FAILURES: u32 = 8;

#[derive(Clone, Debug)]
pub struct StreamRequest {
    pub url: String,
    pub dest_dir: PathBuf,
    /// Nome escolhido (a extensão é trocada pela certa); `None` deduz do endereço.
    pub file_name: Option<String>,
    /// Pedaços baixados ao mesmo tempo.
    pub connections: usize,
    pub limiter: Option<Arc<RateLimiter>>,
    pub headers: HeaderMap,
    pub quality: Quality,
    /// Converte `.ts` em `.mp4` no fim, se o FFmpeg estiver disponível.
    pub convert_to_mp4: bool,
}

/// Baixa o vídeo (ou grava a live) de `req.url`.
///
/// - `cancel`: interrompe com [`EngineError::Cancelled`] (pausa ou remoção).
/// - `stop`: encerra a gravação de uma live guardando o que já chegou.
pub async fn download_stream(
    client: &Client,
    req: &StreamRequest,
    progress: Arc<Progress>,
    cancel: CancellationToken,
    stop: CancellationToken,
) -> Result<PathBuf> {
    let origin = Url::parse(&req.url)
        .map_err(|_| EngineError::InvalidPlaylist(format!("endereço inválido: {}", req.url)))?;
    let source = Source {
        client,
        headers: &req.headers,
        limiter: req.limiter.as_deref(),
        cancel: &cancel,
        origin: &origin,
    };
    let (media_url, mut media) = open_media(&source, &req.url, req.quality).await?;
    let was_live = !media.ended;
    let extension = if media.is_fmp4() { "mp4" } else { "ts" };
    let name = output_name(req, &media_url, extension);
    let Target {
        final_path,
        part_path,
        part,
    } = target::reserve(&req.dest_dir, &name)?;
    part.set_len(0)?;
    let mut out = BufWriter::with_capacity(1 << 20, tokio::fs::File::from_std(part));

    progress.reset_media();
    progress.set_total(None);
    progress.live.store(was_live, Ordering::Relaxed);
    let _live = LiveFlag(&progress);
    if let Some((init_url, range)) = media.init.clone() {
        tokio::select! {
            biased;
            _ = stop.cancelled() => {}
            bytes = source.fetch(&init_url, range, MAX_SEGMENT_BYTES) => write(&mut out, &bytes?.1, &progress).await?,
        }
    }

    let mut next: Option<u64> = None;
    let mut idle = Duration::ZERO;
    let mut reload_failures = 0;
    loop {
        let fresh: Vec<MediaSegment> = media
            .segments
            .iter()
            .filter(|s| next.is_none_or(|n| s.sequence >= n))
            .cloned()
            .collect();
        if let Some(last) = fresh.last() {
            next = Some(last.sequence.saturating_add(1));
            idle = Duration::ZERO;
        }
        let total_segments = media.ended.then_some(media.segments.len());
        match save_segments(
            &source,
            &fresh,
            req.connections,
            &mut out,
            &progress,
            &stop,
            total_segments,
        )
        .await
        {
            Ok(()) => {}
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            // Live: um pedaço que sumiu do servidor encerra a gravação, guardando o que já veio.
            Err(_) if was_live && progress.downloaded() > 0 => break,
            Err(e) => return Err(e),
        }
        if media.ended || stop.is_cancelled() {
            break;
        }

        // Live: espera metade da duração de um pedaço e lê a lista de novo.
        let wait = Duration::from_secs_f64((media.target_duration / 2.0).max(1.0));
        tokio::select! {
            _ = cancel.cancelled() => return Err(EngineError::Cancelled),
            _ = stop.cancelled() => break,
            _ = tokio::time::sleep(wait) => {}
        }
        idle += wait;
        if idle.as_secs_f64() > media.target_duration * LIVE_IDLE_TARGETS {
            break; // a transmissão parou de mandar pedaços sem avisar o fim
        }
        match source.media_playlist(&media_url).await {
            Ok(updated) => {
                reload_failures = 0;
                media = updated;
            }
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            Err(e) if e.is_retryable() && reload_failures < MAX_RELOAD_FAILURES => {
                reload_failures += 1
            }
            Err(_) => break, // a live saiu do ar: fica o que foi gravado
        }
    }

    out.flush().await?;
    out.into_inner().sync_data().await?;
    if progress.downloaded() == 0 {
        let _ = std::fs::remove_file(&part_path);
        return Err(EngineError::InvalidPlaylist("nada foi gravado".into()));
    }
    progress.live.store(false, Ordering::Relaxed);
    progress.set_total(Some(progress.downloaded()));
    let path = target::finish(&part_path, &final_path)?;
    let _ = target::mark_from_internet(&path, &req.url);
    if extension == "ts" && req.convert_to_mp4 {
        if let Some(ffmpeg) = remux::find_ffmpeg() {
            // Sem conversão (falha ou pausa no meio), o `.ts` pronto fica como está.
            return Ok(remux::ts_to_mp4(&ffmpeg, &path, &cancel)
                .await
                .unwrap_or(path));
        }
    }
    Ok(path)
}

/// Garante que a marca "ao vivo" some em qualquer saída, até nos erros.
struct LiveFlag<'a>(&'a Progress);

impl Drop for LiveFlag<'_> {
    fn drop(&mut self) {
        self.0.live.store(false, Ordering::Relaxed);
    }
}

/// Abre a lista de pedaços, passando pela lista de qualidades se houver.
async fn open_media(
    source: &Source<'_>,
    url: &str,
    quality: Quality,
) -> Result<(String, MediaPlaylist)> {
    let media_url = match source.playlist(url).await? {
        Playlist::Media(media) => return check(url.to_string(), media),
        Playlist::Master(variants) => {
            let chosen = choose(&variants, quality)
                .ok_or_else(|| EngineError::InvalidPlaylist("sem qualidades".into()))?;
            if chosen.separate_audio {
                return Err(EngineError::Unsupported(
                    "este vídeo traz o áudio numa lista separada, o que o Rajada ainda não sabe juntar".into(),
                ));
            }
            chosen.url.clone()
        }
    };
    let media = source.media_playlist(&media_url).await?;
    check(media_url, media)
}

fn check(url: String, media: MediaPlaylist) -> Result<(String, MediaPlaylist)> {
    if media.protected {
        return Err(EngineError::Protected);
    }
    Ok((url, media))
}

fn output_name(req: &StreamRequest, media_url: &str, extension: &str) -> String {
    let stem = req
        .file_name
        .as_deref()
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .map(|n| match n.rsplit_once('.') {
            Some((stem, ext)) if ext.len() <= 5 && !stem.is_empty() => stem.to_string(),
            _ => n.to_string(),
        })
        .or_else(|| name_from_url(&req.url))
        .or_else(|| name_from_url(media_url))
        .unwrap_or_else(|| "video".to_string());
    sanitize_file_name(&format!("{stem}.{extension}"))
}

/// Baixa `segments` em paralelo e grava na ordem. Para entre um pedaço e outro se
/// `stop` for acionado (o que já foi gravado fica).
async fn save_segments(
    source: &Source<'_>,
    segments: &[MediaSegment],
    connections: usize,
    out: &mut BufWriter<tokio::fs::File>,
    progress: &Progress,
    stop: &CancellationToken,
    total_segments: Option<usize>,
) -> Result<()> {
    let mut pending = stream::iter(segments.iter().cloned())
        .map(|segment| async move {
            let (_, bytes) = source
                .fetch(&segment.url, segment.byte_range, MAX_SEGMENT_BYTES)
                .await?;
            Ok::<_, EngineError>((segment, bytes))
        })
        .buffered(connections.clamp(1, 16));
    loop {
        // "Parar" vale na hora, sem esperar o pedaço que está chegando.
        let next = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            next = pending.try_next() => next?,
        };
        let Some((segment, bytes)) = next else { break };
        write(out, &bytes, progress).await?;
        let done = progress.add_media(segment.duration);
        if let Some(total) = total_segments.filter(|&t| t > 0) {
            // Estimativa do tamanho final pela média dos pedaços já baixados.
            let estimate = progress.downloaded() / done.max(1) * total as u64;
            progress.set_total(Some(estimate.max(progress.downloaded())));
        }
        if stop.is_cancelled() {
            break;
        }
    }
    Ok(())
}

async fn write(
    out: &mut BufWriter<tokio::fs::File>,
    bytes: &[u8],
    progress: &Progress,
) -> Result<()> {
    out.write_all(bytes).await?;
    progress
        .downloaded
        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
    Ok(())
}

/// Tudo o que é preciso para pedir algo ao site "como o navegador".
struct Source<'a> {
    client: &'a Client,
    headers: &'a HeaderMap,
    limiter: Option<&'a RateLimiter>,
    cancel: &'a CancellationToken,
    /// Endereço que o usuário (ou o navegador) entregou: cookies só vão para este site.
    origin: &'a Url,
}

impl Source<'_> {
    async fn playlist(&self, url: &str) -> Result<Playlist> {
        // Endereços relativos valem a partir do endereço final (depois de redirecionar).
        let (base, bytes) = self.fetch(url, None, MAX_PLAYLIST_BYTES).await?;
        parse(&String::from_utf8_lossy(&bytes), &base)
    }

    async fn media_playlist(&self, url: &str) -> Result<MediaPlaylist> {
        match self.playlist(url).await? {
            Playlist::Media(media) => Ok(media),
            Playlist::Master(_) => Err(EngineError::InvalidPlaylist(
                "esperava a lista de pedaços".into(),
            )),
        }
    }

    /// Baixa um pedaço inteiro para a memória (até `max` bytes), tentando de novo em
    /// falhas passageiras. Devolve também o endereço final, depois de redirecionar.
    async fn fetch(
        &self,
        url: &str,
        range: Option<(u64, u64)>,
        max: usize,
    ) -> Result<(Url, Bytes)> {
        let mut attempt = 0;
        loop {
            match self.fetch_once(url, range, max).await {
                Ok(bytes) => return Ok(bytes),
                Err(e) if e.is_retryable() && attempt < MAX_RETRIES => {
                    attempt += 1;
                    let backoff = Duration::from_millis(250 * 2u64.pow(attempt));
                    tokio::select! {
                        _ = self.cancel.cancelled() => return Err(EngineError::Cancelled),
                        _ = tokio::time::sleep(backoff) => {}
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn fetch_once(
        &self,
        url: &str,
        range: Option<(u64, u64)>,
        max: usize,
    ) -> Result<(Url, Bytes)> {
        let target = Url::parse(url)
            .map_err(|_| EngineError::InvalidPlaylist(format!("endereço inválido: {url}")))?;
        if is_local(&target) && !is_local(self.origin) {
            return Err(EngineError::InvalidPlaylist(
                "a lista aponta para um endereço da rede local".into(),
            ));
        }
        let mut request = self
            .client
            .get(target.clone())
            .headers(self.headers_for(&target));
        if let Some((len, start)) = range {
            let end = start
                .checked_add(len.max(1) - 1)
                .ok_or_else(|| EngineError::InvalidPlaylist("trecho inválido".into()))?;
            request = request.header(RANGE, format!("bytes={start}-{end}"));
        }
        let response = tokio::select! {
            _ = self.cancel.cancelled() => return Err(EngineError::Cancelled),
            r = request.send() => r?,
        };
        let status = response.status();
        if !status.is_success() {
            return Err(EngineError::Status(status.as_u16()));
        }
        if range.is_some() && status == StatusCode::OK {
            // Pedir só um trecho e receber o arquivo inteiro a cada pedaço gastaria a
            // conexão ao quadrado.
            return Err(EngineError::Unsupported(
                "o servidor deste vídeo não entrega trechos".into(),
            ));
        }
        let too_big = || EngineError::InvalidPlaylist("um pedaço do vídeo é grande demais".into());
        let declared = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        if declared.is_some_and(|n| n > max as u64) {
            return Err(too_big());
        }
        let final_url = response.url().clone();
        let mut body = Vec::new();
        let mut chunks = response.bytes_stream();
        loop {
            let next = tokio::select! {
                _ = self.cancel.cancelled() => return Err(EngineError::Cancelled),
                n = chunks.next() => n,
            };
            let Some(chunk) = next else { break };
            let chunk = chunk?;
            if body.len() + chunk.len() > max {
                return Err(too_big());
            }
            throttle(self.limiter, chunk.len(), self.cancel).await?;
            body.extend_from_slice(&chunk);
        }
        if let Some((len, _)) = range {
            if (body.len() as u64) < len {
                return Err(EngineError::Incomplete);
            }
        }
        Ok((final_url, Bytes::from(body)))
    }

    /// Cookies e login só vão para o mesmo site do endereço original.
    fn headers_for(&self, target: &Url) -> HeaderMap {
        let mut headers = self.headers.clone();
        if site_of(target) != site_of(self.origin) {
            headers.remove(COOKIE);
            headers.remove(AUTHORIZATION);
        }
        headers
    }
}

/// "Site" aproximado (domínio principal): `cdn.exemplo.com.br` → `exemplo.com.br`.
fn site_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if url
        .host()
        .is_some_and(|h| !matches!(h, url::Host::Domain(_)))
    {
        return host; // endereço IP: só ele mesmo
    }
    let labels: Vec<&str> = host.split('.').collect();
    let short = labels.len() > 2 && labels[labels.len() - 2].len() <= 3; // exemplo.com.br, exemplo.co.uk
    let keep = if short { 3 } else { 2 };
    labels[labels.len().saturating_sub(keep)..].join(".")
}

/// Endereço do próprio computador ou da rede local.
fn is_local(url: &Url) -> bool {
    let ip = match url.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            return d == "localhost" || d.ends_with(".localhost");
        }
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip),
        None => return false,
    };
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn site_groups_subdomains_and_country_domains() {
        assert_eq!(
            site_of(&url("https://cdn.exemplo.com.br/a.ts")),
            "exemplo.com.br"
        );
        assert_eq!(
            site_of(&url("https://video.exemplo.com/a.ts")),
            site_of(&url("https://exemplo.com/"))
        );
        assert_ne!(
            site_of(&url("https://outro.com/a.ts")),
            site_of(&url("https://exemplo.com/"))
        );
        assert_eq!(site_of(&url("http://10.0.0.5:8080/a.ts")), "10.0.0.5");
    }

    #[test]
    fn local_addresses_are_recognized() {
        for local in [
            "http://localhost/x",
            "http://127.0.0.1/x",
            "http://192.168.0.10/x",
            "http://10.1.2.3/x",
            "http://[::1]/x",
            "http://[fd00::1]/x",
        ] {
            assert!(is_local(&url(local)), "{local}");
        }
        for public in [
            "https://exemplo.com/x",
            "http://8.8.8.8/x",
            "http://[2001:db8::1]/x",
        ] {
            assert!(!is_local(&url(public)), "{public}");
        }
    }

    #[test]
    fn cookies_stay_on_the_original_site() {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, "sessao=1".parse().unwrap());
        headers.insert(AUTHORIZATION, "Bearer x".parse().unwrap());
        let (origin, cancel, client) = (
            url("https://www.exemplo.com/aula.m3u8"),
            CancellationToken::new(),
            Client::new(),
        );
        let source = Source {
            client: &client,
            headers: &headers,
            limiter: None,
            cancel: &cancel,
            origin: &origin,
        };
        assert!(source
            .headers_for(&url("https://cdn.exemplo.com/seg1.ts"))
            .contains_key(COOKIE));
        let other = source.headers_for(&url("https://estranho.net/seg1.ts"));
        assert!(!other.contains_key(COOKIE) && !other.contains_key(AUTHORIZATION));
    }
}
