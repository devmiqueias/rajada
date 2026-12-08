//! Leitura de listas HLS (`.m3u8`): a lista de qualidades (master) e a lista de
//! pedaços de vídeo (media), seguindo a RFC 8216 no que importa para baixar.

use url::Url;

use crate::error::{EngineError, Result};

/// Intervalo entre releituras de uma live vem da duração do pedaço: limitado aqui.
const MIN_TARGET_SECS: f64 = 1.0;
const MAX_TARGET_SECS: f64 = 60.0;
/// Maior duração aceita para um pedaço (o resto é número absurdo da lista).
const MAX_SEGMENT_SECS: f64 = 3600.0;
/// Nomes de arquivo genéricos que não dizem nada sobre o vídeo.
const GENERIC_STEMS: [&str; 8] = [
    "index",
    "playlist",
    "master",
    "chunklist",
    "prog_index",
    "manifest",
    "media",
    "mono",
];

/// Uma qualidade oferecida pela lista master.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    pub url: String,
    /// Bits por segundo declarados pelo site.
    pub bandwidth: u64,
    /// Largura e altura, quando o site informa.
    pub resolution: Option<(u32, u32)>,
    /// O áudio vem numa lista separada: juntar exige o FFmpeg.
    pub separate_audio: bool,
}

impl Variant {
    pub fn height(&self) -> Option<u32> {
        self.resolution.map(|(_, h)| h)
    }
}

/// Trecho `(tamanho, início)` de um arquivo maior (`#EXT-X-BYTERANGE`).
pub type ByteRange = (u64, u64);

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSegment {
    pub url: String,
    /// Duração em segundos.
    pub duration: f64,
    /// Número de sequência: identifica o pedaço mesmo depois que a lista de uma live anda.
    pub sequence: u64,
    pub byte_range: Option<ByteRange>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaPlaylist {
    pub target_duration: f64,
    pub segments: Vec<MediaSegment>,
    /// `true` quando a lista está completa (vídeo gravado); `false` numa live.
    pub ended: bool,
    /// Cabeçalho de vídeos em pedaços MP4 (`#EXT-X-MAP`): vai no começo do arquivo.
    pub init: Option<(String, Option<ByteRange>)>,
    /// Algum pedaço é criptografado (DRM ou chave AES): o Rajada não baixa.
    pub protected: bool,
}

impl MediaPlaylist {
    /// Os pedaços estão em MP4 fragmentado (gera `.mp4`); senão são MPEG-TS (`.ts`).
    pub fn is_fmp4(&self) -> bool {
        self.init.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Playlist {
    Master(Vec<Variant>),
    Media(MediaPlaylist),
}

/// Qualidade pedida pela pessoa.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Best,
    /// A melhor com altura até este valor (ex.: 720 para "até 720p").
    MaxHeight(u32),
}

/// O endereço parece uma lista HLS (termina em `.m3u8`, sem contar a consulta).
pub fn is_hls_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".m3u8"))
}

/// Nome de arquivo sugerido pelo endereço, sem extensão; `None` se for genérico.
pub fn name_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let segments: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    for segment in segments.iter().rev() {
        let decoded = crate::probe::percent_decode(segment);
        let stem = decoded
            .rsplit_once('.')
            .map_or(decoded.as_str(), |(s, _)| s)
            .trim()
            .to_string();
        let generic = stem.is_empty()
            || GENERIC_STEMS.iter().any(|g| stem.eq_ignore_ascii_case(g))
            || stem
                .chars()
                .all(|c| c.is_ascii_digit() || c == '_' || c == '-');
        if !generic {
            return Some(stem);
        }
    }
    None
}

/// Escolhe a qualidade pedida entre as oferecidas.
pub fn choose(variants: &[Variant], quality: Quality) -> Option<&Variant> {
    let by_quality = |v: &&Variant| (v.height().unwrap_or(0), v.bandwidth);
    match quality {
        Quality::Best => variants.iter().max_by_key(by_quality),
        Quality::MaxHeight(limit) => variants
            .iter()
            .filter(|v| v.height().is_some_and(|h| h <= limit))
            .max_by_key(by_quality)
            .or_else(|| variants.iter().min_by_key(by_quality)),
    }
}

pub fn parse(text: &str, base: &Url) -> Result<Playlist> {
    let text = text.trim_start_matches('\u{feff}');
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(EngineError::InvalidPlaylist(
            "o endereço não é uma lista de vídeo HLS".into(),
        ));
    }
    if text
        .lines()
        .any(|l| l.trim_start().starts_with("#EXT-X-STREAM-INF"))
    {
        parse_master(text, base).map(Playlist::Master)
    } else {
        parse_media(text, base).map(Playlist::Media)
    }
}

fn resolve(base: &Url, uri: &str) -> Result<String> {
    base.join(uri.trim())
        .map(String::from)
        .map_err(|_| EngineError::InvalidPlaylist(format!("endereço inválido na lista: {uri}")))
}

fn parse_master(text: &str, base: &Url) -> Result<Vec<Variant>> {
    let audio_groups_with_uri: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("#EXT-X-MEDIA:"))
        .map(attributes)
        .filter(|a| attr(a, "TYPE") == Some("AUDIO") && attr(a, "URI").is_some())
        .filter_map(|a| attr(&a, "GROUP-ID").map(str::to_string))
        .collect();
    let mut variants = Vec::new();
    let mut pending: Option<Vec<(String, String)>> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(attributes(rest));
        } else if line.starts_with('#') {
            continue;
        } else if let Some(attrs) = pending.take() {
            let resolution = attr(&attrs, "RESOLUTION").and_then(|r| {
                let (w, h) = r.split_once(['x', 'X'])?;
                Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
            });
            variants.push(Variant {
                url: resolve(base, line)?,
                bandwidth: attr(&attrs, "BANDWIDTH")
                    .and_then(|b| b.parse().ok())
                    .unwrap_or(0),
                resolution,
                separate_audio: attr(&attrs, "AUDIO")
                    .is_some_and(|g| audio_groups_with_uri.iter().any(|x| x == g)),
            });
        }
    }
    if variants.is_empty() {
        return Err(EngineError::InvalidPlaylist(
            "a lista não traz nenhuma qualidade".into(),
        ));
    }
    Ok(variants)
}

fn parse_media(text: &str, base: &Url) -> Result<MediaPlaylist> {
    let mut list = MediaPlaylist::default();
    let mut sequence = 0u64;
    let mut duration: Option<f64> = None;
    let mut range: Option<(u64, Option<u64>)> = None;
    // Fim do último trecho de cada endereço: `#EXT-X-BYTERANGE` sem início continua dele.
    let mut last_end: Option<(String, u64)> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            list.target_duration = seconds(v);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            sequence = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            duration = Some(seconds(v.split(',').next().unwrap_or("0")));
        } else if let Some(v) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range =
                Some(parse_byte_range(v).ok_or_else(|| {
                    EngineError::InvalidPlaylist(format!("trecho inválido: {v}"))
                })?);
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            list.protected |=
                attr(&attributes(v), "METHOD").is_some_and(|m| !m.eq_ignore_ascii_case("NONE"));
        } else if line.starts_with("#EXT-X-SESSION-KEY") {
            list.protected = true;
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = attributes(v);
            let uri = attr(&attrs, "URI")
                .ok_or_else(|| EngineError::InvalidPlaylist("cabeçalho sem endereço".into()))?;
            let map_range = attr(&attrs, "BYTERANGE")
                .and_then(parse_byte_range)
                .map(|(len, start)| (len, start.unwrap_or(0)));
            list.init = Some((resolve(base, uri)?, map_range));
        } else if line == "#EXT-X-ENDLIST" || line.eq_ignore_ascii_case("#EXT-X-PLAYLIST-TYPE:VOD")
        {
            list.ended = true;
        } else if line.starts_with('#') {
            continue;
        } else {
            let url = resolve(base, line)?;
            let byte_range = match range.take() {
                Some((len, start)) => {
                    let start = start
                        .or_else(|| {
                            last_end
                                .as_ref()
                                .filter(|(u, _)| *u == url)
                                .map(|(_, end)| *end)
                        })
                        .unwrap_or(0);
                    let end = start
                        .checked_add(len)
                        .ok_or_else(|| EngineError::InvalidPlaylist("trecho inválido".into()))?;
                    last_end = Some((url.clone(), end));
                    Some((len, start))
                }
                None => None,
            };
            list.segments.push(MediaSegment {
                url,
                duration: duration.take().unwrap_or(0.0),
                sequence,
                byte_range,
            });
            sequence = sequence.saturating_add(1);
        }
    }
    if list.target_duration <= 0.0 {
        list.target_duration = list.segments.iter().map(|s| s.duration).fold(0.0, f64::max);
    }
    list.target_duration = list.target_duration.clamp(MIN_TARGET_SECS, MAX_TARGET_SECS);
    Ok(list)
}

/// Duração em segundos; valores absurdos (negativos, infinitos, "nan") viram 0.
fn seconds(text: &str) -> f64 {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map_or(0.0, |s| s.min(MAX_SEGMENT_SECS))
}

/// `"tamanho[@início]"`, sem trecho vazio nem que passe do maior arquivo possível.
fn parse_byte_range(value: &str) -> Option<(u64, Option<u64>)> {
    let value = value.trim();
    let (len, start) = match value.split_once('@') {
        Some((len, start)) => (
            len.trim().parse::<u64>().ok()?,
            Some(start.trim().parse::<u64>().ok()?),
        ),
        None => (value.parse::<u64>().ok()?, None),
    };
    if len == 0 || start.is_some_and(|s| s.checked_add(len).is_none()) {
        return None;
    }
    Some((len, start))
}

/// Lê `CHAVE=valor,CHAVE="valor, com vírgula"`.
fn attributes(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else {
            break;
        };
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            match quoted.split_once('"') {
                Some((v, tail)) => (v, tail.trim_start_matches(',')),
                None => (quoted, ""),
            }
        } else {
            match after.split_once(',') {
                Some((v, tail)) => (v, tail),
                None => (after, ""),
            }
        };
        out.push((key.trim().to_ascii_uppercase(), value.trim().to_string()));
        rest = next.trim_start();
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absurd_numbers_do_not_break_the_reader() {
        let base = Url::parse("https://x.com/v/lista.m3u8").unwrap();
        for target in ["inf", "nan", "1e30", "-5"] {
            let text = format!(
                "#EXTM3U
#EXT-X-TARGETDURATION:{target}
#EXTINF:nan,
a.ts
"
            );
            let Playlist::Media(media) = parse(&text, &base).unwrap() else {
                panic!("esperava media")
            };
            assert!(
                (MIN_TARGET_SECS..=MAX_TARGET_SECS).contains(&media.target_duration),
                "{target}"
            );
            assert_eq!(media.segments[0].duration, 0.0);
        }
        let overflow = format!(
            "#EXTM3U
#EXT-X-BYTERANGE:10@{}
a.ts
",
            u64::MAX - 1
        );
        assert!(parse(&overflow, &base).is_err());
        let chained = format!(
            "#EXTM3U
#EXT-X-BYTERANGE:{}@1
a.ts
#EXT-X-BYTERANGE:5
a.ts
",
            u64::MAX - 1
        );
        assert!(parse(&chained, &base).is_err());
        let sequence = format!(
            "#EXTM3U
#EXT-X-MEDIA-SEQUENCE:{}
#EXTINF:1,
a.ts
#EXTINF:1,
b.ts
",
            u64::MAX
        );
        assert!(parse(&sequence, &base).is_ok());
    }

    fn base() -> Url {
        Url::parse("https://cdn.exemplo.com/aulas/aula-1/master.m3u8").unwrap()
    }

    const MASTER: &str = "#EXTM3U\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"pt\",URI=\"audio/pt.m3u8\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\n\
360p/index.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1280x720\n\
720p/index.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,AUDIO=\"aud\"\n\
https://outro.cdn/1080p.m3u8\n";

    #[test]
    fn reads_master_with_relative_and_absolute_addresses() {
        let Playlist::Master(v) = parse(MASTER, &base()).unwrap() else {
            panic!("esperava master")
        };
        assert_eq!(v.len(), 3);
        assert_eq!(
            v[0].url,
            "https://cdn.exemplo.com/aulas/aula-1/360p/index.m3u8"
        );
        assert_eq!(v[0].resolution, Some((640, 360)));
        assert_eq!(v[1].bandwidth, 2_800_000);
        assert_eq!(v[2].url, "https://outro.cdn/1080p.m3u8");
        assert!(v[2].separate_audio && !v[0].separate_audio);
    }

    #[test]
    fn chooses_best_or_the_best_up_to_a_height() {
        let Playlist::Master(v) = parse(MASTER, &base()).unwrap() else {
            panic!()
        };
        assert_eq!(choose(&v, Quality::Best).unwrap().height(), Some(1080));
        assert_eq!(
            choose(&v, Quality::MaxHeight(720)).unwrap().height(),
            Some(720)
        );
        assert_eq!(
            choose(&v, Quality::MaxHeight(240)).unwrap().height(),
            Some(360),
            "nada cabe: a menor"
        );
    }

    #[test]
    fn reads_vod_media_playlist() {
        let text = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:10\n\
#EXTINF:6.0,\nseg10.ts\n#EXTINF:5.5,titulo\nseg11.ts\n#EXT-X-ENDLIST\n";
        let Playlist::Media(m) = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert!(m.ended && !m.protected && !m.is_fmp4());
        assert_eq!(m.target_duration, 6.0);
        assert_eq!(m.segments.len(), 2);
        assert_eq!(m.segments[1].sequence, 11);
        assert_eq!(m.segments[1].duration, 5.5);
        assert_eq!(
            m.segments[0].url,
            "https://cdn.exemplo.com/aulas/aula-1/seg10.ts"
        );
    }

    #[test]
    fn live_playlist_has_no_end() {
        let text =
            "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:500\n#EXTINF:4,\na.ts\n";
        let Playlist::Media(m) = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert!(!m.ended);
        assert_eq!(m.segments[0].sequence, 500);
    }

    #[test]
    fn encrypted_or_drm_streams_are_marked_protected() {
        for key in [
            "#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"",
            "#EXT-X-KEY:METHOD=SAMPLE-AES,KEYFORMAT=\"com.apple.streamingkeydelivery\"",
        ] {
            let text = format!(
                "#EXTM3U\n#EXT-X-TARGETDURATION:4\n{key}\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n"
            );
            let Playlist::Media(m) = parse(&text, &base()).unwrap() else {
                panic!()
            };
            assert!(m.protected, "{key}");
        }
        let open = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\na.ts\n";
        let Playlist::Media(m) = parse(open, &base()).unwrap() else {
            panic!()
        };
        assert!(!m.protected);
    }

    #[test]
    fn fmp4_init_and_byte_ranges() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"\n\
#EXTINF:4,\n#EXT-X-BYTERANGE:1000@720\nvideo.mp4\n#EXTINF:4,\n#EXT-X-BYTERANGE:500\nvideo.mp4\n#EXT-X-ENDLIST\n";
        let Playlist::Media(m) = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert!(m.is_fmp4());
        assert_eq!(
            m.init,
            Some((
                "https://cdn.exemplo.com/aulas/aula-1/init.mp4".into(),
                Some((720, 0))
            ))
        );
        assert_eq!(m.segments[0].byte_range, Some((1000, 720)));
        assert_eq!(
            m.segments[1].byte_range,
            Some((500, 1720)),
            "sem início: continua do trecho anterior"
        );
    }

    #[test]
    fn rejects_text_that_is_not_hls() {
        assert!(matches!(
            parse("<html>", &base()),
            Err(EngineError::InvalidPlaylist(_))
        ));
        assert!(matches!(
            parse("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n", &base()),
            Err(EngineError::InvalidPlaylist(_))
        ));
    }

    #[test]
    fn detects_hls_addresses_and_useful_names() {
        assert!(is_hls_url("https://x.com/v/master.M3U8?token=1"));
        assert!(!is_hls_url("https://x.com/v/arquivo.mp4"));
        assert_eq!(
            name_from_url("https://x.com/cursos/aula-07-juros/index.m3u8").as_deref(),
            Some("aula-07-juros")
        );
        assert_eq!(
            name_from_url("https://x.com/minha%20live.m3u8").as_deref(),
            Some("minha live")
        );
        assert_eq!(name_from_url("https://x.com/1234/playlist.m3u8"), None);
    }

    #[test]
    fn attribute_values_may_contain_commas_in_quotes() {
        let a = attributes("CODECS=\"avc1,mp4a\",BANDWIDTH=10,NAME=\"x\"");
        assert_eq!(attr(&a, "CODECS"), Some("avc1,mp4a"));
        assert_eq!(attr(&a, "BANDWIDTH"), Some("10"));
        assert_eq!(attr(&a, "NAME"), Some("x"));
    }
}
