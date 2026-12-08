//! Ponte com o navegador (native messaging).
//!
//! A extensão chama o próprio executável do Rajada como "host nativo". Nesse modo ele
//! lê o pedido pela entrada padrão, grava um arquivo na caixa de entrada (`pedidos/`,
//! dentro da pasta de dados do usuário) e cutuca o app com `Rajada --pedidos`.
//! Nenhuma porta de rede é aberta e os cookies nunca aparecem na linha de comando.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Nome do host registrado nos navegadores (o mesmo da extensão).
pub const HOST_NAME: &str = "app.rajada.ponte";
/// Identidade fixa da extensão no Chrome/Edge (vem da chave pública em `extension/manifest.json`).
pub const CHROMIUM_EXTENSION_ID: &str = "glkmlmjbabmpgfnebnlgihgnkoidfbjf";
/// Identidade da extensão no Firefox (`browser_specific_settings.gecko.id`).
pub const FIREFOX_EXTENSION_ID: &str = "rajada@rajada.app";
/// Argumento que avisa o app de que há pedidos novos na caixa de entrada.
pub const INBOX_FLAG: &str = "--pedidos";
/// Mesmo identificador de `tauri.conf.json`: a pasta de dados é a mesma do app.
const APP_IDENTIFIER: &str = "app.rajada.downloads";
const MAX_MESSAGE_BYTES: usize = 1 << 20;
const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_NAME_BYTES: usize = 512;
/// Cookies, página de origem e navegador maiores que isso são descartados.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Arquivo de pedido maior que isso não é lido.
const MAX_REQUEST_FILE_BYTES: u64 = 256 * 1024;
/// Pedidos por leitura da caixa de entrada.
const MAX_REQUESTS_PER_PASS: usize = 50;
/// Pedido esquecido na caixa (o app não abriu): mais velho que isso é descartado sem baixar.
const MAX_REQUEST_AGE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Um download que o navegador passou para o Rajada.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserRequest {
    pub url: String,
    /// Nome do arquivo que o navegador ia usar.
    #[serde(default)]
    pub nome: Option<String>,
    /// Página onde o link estava (cabeçalho Referer).
    #[serde(default)]
    pub origem: Option<String>,
    /// Cookies do site, para downloads que exigem login.
    #[serde(default)]
    pub cookie: Option<String>,
    /// Identificação do navegador (User-Agent).
    #[serde(default)]
    pub navegador: Option<String>,
    /// Vídeo HLS (lista `.m3u8`) achado na página: gravado em pedaços, pode ser live.
    #[serde(default)]
    pub video: bool,
}

#[derive(Deserialize)]
#[serde(tag = "tipo", rename_all = "lowercase")]
enum Message {
    /// A extensão só quer saber se o Rajada está instalado.
    Ping,
    Baixar(BrowserRequest),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erro: Option<String>,
    pub versao: &'static str,
}

impl Reply {
    fn ok() -> Self {
        Self {
            ok: true,
            erro: None,
            versao: env!("CARGO_PKG_VERSION"),
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            erro: Some(message.into()),
            versao: env!("CARGO_PKG_VERSION"),
        }
    }
}

/// O navegador abriu o Rajada como host nativo? O Chrome/Edge passa a origem
/// `chrome-extension://…/`; o Firefox passa o caminho do manifesto e o id da extensão.
pub fn is_host_invocation(args: &[String]) -> bool {
    args.get(1)
        .is_some_and(|a| a.starts_with("chrome-extension://"))
        || args.iter().skip(1).any(|a| a == FIREFOX_EXTENSION_ID)
}

/// Modo host: responde a cada mensagem até o navegador fechar a conexão.
pub fn run_host() -> i32 {
    let (stdin, stdout) = (io::stdin(), io::stdout());
    let (mut input, mut output) = (stdin.lock(), stdout.lock());
    let inbox = inbox_dir();
    loop {
        let bytes = match read_message(&mut input) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return 0,
            Err(_) => return 1,
        };
        let reply = handle(&bytes, &inbox, nudge_app);
        if write_message(&mut output, &reply).is_err() {
            return 1;
        }
    }
}

/// Pasta onde o host deixa os pedidos e o app os recolhe.
pub fn inbox_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_IDENTIFIER)
        .join("pedidos")
}

/// Executável do app. No Linux em AppImage, o caminho estável é o do próprio `.AppImage`.
pub fn app_executable() -> io::Result<PathBuf> {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        return Ok(PathBuf::from(appimage));
    }
    std::env::current_exe()
}

fn handle(bytes: &[u8], inbox: &Path, nudge: impl Fn() -> io::Result<()>) -> Reply {
    let request = match serde_json::from_slice::<Message>(bytes) {
        Ok(Message::Ping) => return Reply::ok(),
        Ok(Message::Baixar(request)) => request,
        Err(_) => return Reply::failed("Pedido em formato desconhecido."),
    };
    let request = match validate(request) {
        Ok(request) => request,
        Err(message) => return Reply::failed(message),
    };
    let path = match write_request(inbox, &request) {
        Ok(path) => path,
        Err(e) => return Reply::failed(format!("Não consegui entregar o pedido ao Rajada: {e}")),
    };
    match nudge() {
        Ok(()) => Reply::ok(),
        Err(e) => {
            // O navegador vai continuar o download: o pedido (com cookies) não pode ficar para trás.
            let _ = std::fs::remove_file(&path);
            Reply::failed(format!("Não consegui abrir o Rajada: {e}"))
        }
    }
}

/// Aceita só http/https, com tamanhos limitados; do nome fica só a parte final.
fn validate(mut request: BrowserRequest) -> Result<BrowserRequest, String> {
    request.url = request.url.trim().to_string();
    let lower = request.url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Só dá para baixar endereços http ou https.".into());
    }
    if request.url.len() > MAX_URL_BYTES {
        return Err("Endereço longo demais.".into());
    }
    request.nome = request
        .nome
        .as_deref()
        .and_then(|n| n.rsplit(['/', '\\']).next())
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= MAX_NAME_BYTES)
        .map(str::to_string);
    for field in [
        &mut request.cookie,
        &mut request.origem,
        &mut request.navegador,
    ] {
        if field.as_ref().is_some_and(|v| v.len() > MAX_HEADER_BYTES) {
            *field = None;
        }
    }
    Ok(request)
}

/// Grava o pedido de forma atômica: o app nunca lê um arquivo pela metade
/// (ele só recolhe `.json`; o temporário termina em `.json.tmp`).
fn write_request(inbox: &Path, request: &BrowserRequest) -> io::Result<PathBuf> {
    create_private_dir(inbox)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let path = inbox.join(format!("{nanos:024}-{}.json", std::process::id()));
    rajada_queue::write_atomic(&path, &serde_json::to_vec(request)?)?;
    Ok(path)
}

/// A caixa de entrada guarda cookies por instantes: só o próprio usuário pode ler.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// Pega um pedido só para si: renomeia antes de ler, então duas leituras ao mesmo
/// tempo nunca enfileiram o mesmo download. Descarta grandes, velhos e ilegíveis.
fn claim_request(path: &Path) -> Option<BrowserRequest> {
    let claimed = path.with_extension("lendo");
    std::fs::rename(path, &claimed).ok()?;
    let meta = std::fs::metadata(&claimed).ok();
    let fresh = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age <= MAX_REQUEST_AGE);
    let small = meta.is_some_and(|m| m.len() <= MAX_REQUEST_FILE_BYTES);
    let request = (fresh && small)
        .then(|| std::fs::read(&claimed).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let _ = std::fs::remove_file(&claimed);
    request.and_then(|r| validate(r).ok())
}

/// Recolhe e apaga os pedidos da caixa de entrada, do mais antigo ao mais novo.
pub fn take_inbox(inbox: &Path) -> Vec<BrowserRequest> {
    let Ok(entries) = std::fs::read_dir(inbox) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .take(MAX_REQUESTS_PER_PASS)
        .filter_map(|path| claim_request(path))
        .collect()
}

/// Abre (ou cutuca) o app sem prender o processo ao navegador: no Windows o Chrome
/// encerra o "job" do host ao terminar, então o app pede para sair dele.
fn nudge_app() -> io::Result<()> {
    let mut command = Command::new(app_executable()?);
    command
        .arg(INBOX_FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A ponte veio do navegador, que está na frente: ela pode deixar o Rajada trazer a
        // janelinha "Novo download" para a frente com o foco (o Windows bloqueia por padrão).
        // SAFETY: função sem ponteiros; falhar só significa que a janela não ganha o foco.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY,
            );
        }
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
        if command
            .creation_flags(base | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        // O job do navegador não permite sair dele: abre mesmo assim.
        command.creation_flags(base);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn().map(drop)
}

/// Mensagem do navegador: 4 bytes de tamanho (ordem nativa) e depois o JSON.
fn read_message(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "mensagem grande demais",
        ));
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

fn write_message(output: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let bytes = serde_json::to_vec(reply)?;
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("resposta grande demais"))?;
    output.write_all(&len.to_ne_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn frame(json: &str) -> Vec<u8> {
        let mut bytes = (json.len() as u32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(json.as_bytes());
        bytes
    }

    #[test]
    fn recognizes_how_browsers_start_the_host() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_host_invocation(&args(&[
            "Rajada.exe",
            "chrome-extension://glkm/",
            "--parent-window=0"
        ])));
        assert!(is_host_invocation(&args(&[
            "Rajada",
            "/x/app.rajada.ponte.json",
            FIREFOX_EXTENSION_ID
        ])));
        assert!(!is_host_invocation(&args(&["Rajada.exe"])));
        assert!(!is_host_invocation(&args(&["Rajada.exe", INBOX_FLAG])));
    }

    #[test]
    fn reads_framed_messages_until_the_browser_closes() {
        let mut input = io::Cursor::new([frame(r#"{"tipo":"ping"}"#), frame("{}")].concat());
        assert_eq!(
            read_message(&mut input).unwrap().unwrap(),
            br#"{"tipo":"ping"}"#
        );
        assert_eq!(read_message(&mut input).unwrap().unwrap(), b"{}");
        assert!(read_message(&mut input).unwrap().is_none());

        let mut huge = io::Cursor::new(((MAX_MESSAGE_BYTES + 1) as u32).to_ne_bytes().to_vec());
        assert!(read_message(&mut huge).is_err());
    }

    #[test]
    fn writes_reply_with_length_prefix() {
        let mut out = Vec::new();
        write_message(&mut out, &Reply::ok()).unwrap();
        let len = u32::from_ne_bytes(out[..4].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&out[4..]).unwrap();
        assert_eq!(len, out.len() - 4);
        assert_eq!(json["ok"], true);
    }

    #[test]
    fn download_request_goes_to_inbox_and_wakes_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let woke = Cell::new(false);
        let msg = r#"{"tipo":"baixar","url":" https://site.com/a.zip ","nome":"C:\\Users\\x\\Downloads\\a.zip","cookie":"s=1"}"#;

        let reply = handle(msg.as_bytes(), dir.path(), || {
            woke.set(true);
            Ok(())
        });

        assert!(reply.ok, "{reply:?}");
        assert!(woke.get());
        let taken = take_inbox(dir.path());
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].url, "https://site.com/a.zip");
        assert_eq!(
            taken[0].nome.as_deref(),
            Some("a.zip"),
            "só o nome, sem a pasta"
        );
        assert_eq!(taken[0].cookie.as_deref(), Some("s=1"));
        assert!(
            take_inbox(dir.path()).is_empty(),
            "recolher apaga os arquivos"
        );
    }

    #[test]
    fn rejects_other_schemes_and_garbage_without_touching_the_inbox() {
        let dir = tempfile::tempdir().unwrap();
        let never = || -> io::Result<()> { panic!("não deveria abrir o app") };
        for msg in [
            r#"{"tipo":"baixar","url":"file:///etc/passwd"}"#,
            r#"{"tipo":"baixar","url":"javascript:alert(1)"}"#,
            "lixo",
        ] {
            assert!(!handle(msg.as_bytes(), dir.path(), never).ok, "{msg}");
        }
        assert!(handle(br#"{"tipo":"ping"}"#, dir.path(), never).ok);
        assert!(take_inbox(dir.path()).is_empty());
    }

    #[test]
    fn failed_nudge_removes_the_request_with_cookies() {
        let dir = tempfile::tempdir().unwrap();
        let msg = br#"{"tipo":"baixar","url":"https://site.com/a.zip","cookie":"s=1"}"#;
        let reply = handle(msg, dir.path(), || Err(io::Error::other("sem app")));
        assert!(!reply.ok);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn video_flag_arrives_and_old_extensions_default_to_files() {
        let video: BrowserRequest =
            serde_json::from_str(r#"{"url":"https://x.com/live.m3u8","video":true}"#).unwrap();
        assert!(video.video);
        let file: BrowserRequest =
            serde_json::from_str(r#"{"url":"https://x.com/a.zip"}"#).unwrap();
        assert!(!file.video);
    }

    #[test]
    fn oversized_header_fields_are_dropped() {
        let big = "a".repeat(MAX_HEADER_BYTES + 1);
        let req = validate(BrowserRequest {
            url: "https://x.com/a.zip".into(),
            cookie: Some(big),
            ..Default::default()
        })
        .unwrap();
        assert!(req.cookie.is_none());
    }

    #[test]
    fn unreadable_inbox_files_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.json"), "não é json").unwrap();
        std::fs::write(dir.path().join("2.json.tmp"), "pela metade").unwrap();
        assert!(take_inbox(dir.path()).is_empty());
        assert!(!dir.path().join("1.json").exists());
        assert!(
            dir.path().join("2.json.tmp").exists(),
            "temporário de outra gravação não é tocado"
        );
    }
}
