use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("falha de rede: {0}")]
    Http(#[from] reqwest::Error),
    #[error("erro de arquivo: {0}")]
    Io(#[from] std::io::Error),
    #[error("o servidor respondeu com o código {0}")]
    Status(u16),
    #[error("a conexão terminou antes do fim do trecho")]
    Incomplete,
    #[error("download cancelado")]
    Cancelled,
    #[error("o arquivo mudou no servidor durante o download")]
    RemoteChanged,
    #[error("falha interna: {0}")]
    Internal(String),
    #[error("lista de vídeo inválida: {0}")]
    InvalidPlaylist(String),
    #[error("este vídeo é protegido (DRM ou criptografia); o Rajada não baixa conteúdo protegido")]
    Protected,
    #[error("{0}")]
    Unsupported(String),
}

impl EngineError {
    /// Erros passageiros, que valem uma nova tentativa no mesmo trecho.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Http(e) => !e.is_builder() && !e.is_redirect(),
            Self::Incomplete => true,
            Self::Status(code) => *code == 429 || (500..600).contains(code),
            Self::Io(_)
            | Self::Cancelled
            | Self::RemoteChanged
            | Self::Internal(_)
            | Self::InvalidPlaylist(_)
            | Self::Protected
            | Self::Unsupported(_) => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;
