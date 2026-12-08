//! Separa os downloads em pastas pelo tipo de arquivo.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Compressed,
    Documents,
    Music,
    Programs,
    Video,
    Other,
}

const COMPRESSED: &[&str] = &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso"];
const DOCUMENTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "txt", "epub", "csv",
];
const MUSIC: &[&str] = &["mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "wma"];
const PROGRAMS: &[&str] = &[
    "exe", "msi", "msix", "appx", "apk", "dmg", "deb", "rpm", "appimage",
];
const VIDEO: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "wmv", "flv", "m4v", "ts",
];

impl Category {
    /// Todos os tipos, na ordem em que aparecem para a pessoa.
    pub const ALL: [Self; 6] = [
        Self::Compressed,
        Self::Documents,
        Self::Music,
        Self::Programs,
        Self::Video,
        Self::Other,
    ];

    /// Nome da subpasta dentro da pasta de downloads.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Compressed => "Compactados",
            Self::Documents => "Documentos",
            Self::Music => "Músicas",
            Self::Programs => "Programas",
            Self::Video => "Vídeos",
            Self::Other => "Outros",
        }
    }

    pub fn from_file_name(name: &str) -> Self {
        let Some((_, ext)) = name.rsplit_once('.') else {
            return Self::Other;
        };
        let ext = ext.to_ascii_lowercase();
        let table: [(&[&str], Self); 5] = [
            (COMPRESSED, Self::Compressed),
            (DOCUMENTS, Self::Documents),
            (MUSIC, Self::Music),
            (PROGRAMS, Self::Programs),
            (VIDEO, Self::Video),
        ];
        table
            .iter()
            .find(|(exts, _)| exts.contains(&ext.as_str()))
            .map_or(Self::Other, |(_, category)| *category)
    }

    /// Usa o último pedaço do caminho do endereço (sem `?query`).
    pub fn from_url(url: &str) -> Self {
        url::Url::parse(url)
            .ok()
            .and_then(|u| {
                u.path_segments()?
                    .rfind(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .map_or(Self::Other, |name| Self::from_file_name(&name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_category_by_extension_case_insensitive() {
        assert_eq!(Category::from_file_name("filme.MKV"), Category::Video);
        assert_eq!(Category::from_file_name("setup.exe"), Category::Programs);
        assert_eq!(Category::from_file_name("a.tar.gz"), Category::Compressed);
        assert_eq!(Category::from_file_name("musica.flac"), Category::Music);
        assert_eq!(
            Category::from_file_name("contrato.pdf"),
            Category::Documents
        );
        assert_eq!(Category::from_file_name("sem_extensao"), Category::Other);
    }

    #[test]
    fn detects_category_from_url_ignoring_query() {
        assert_eq!(
            Category::from_url("https://x.com/d/app.msi?token=1"),
            Category::Programs
        );
        assert_eq!(Category::from_url("https://x.com/"), Category::Other);
        assert_eq!(Category::from_url("isto não é url"), Category::Other);
    }

    #[test]
    fn folders_are_portuguese() {
        assert_eq!(Category::Video.folder(), "Vídeos");
        assert_eq!(Category::Other.folder(), "Outros");
    }
}
