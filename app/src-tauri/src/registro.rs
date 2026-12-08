//! Apresenta a ponte (`ponte.rs`) aos navegadores: grava o manifesto do host nativo
//! e o registra onde cada navegador procura. Tudo no perfil do usuário, sem
//! permissão de administrador. Roda a cada abertura do app (o executável pode ter
//! mudado de lugar) e só regrava o que mudou.

use std::io;
use std::path::Path;

use serde_json::{json, Value};

use crate::ponte::{CHROMIUM_EXTENSION_ID, FIREFOX_EXTENSION_ID, HOST_NAME};

const DESCRIPTION: &str = "Rajada: recebe downloads do navegador";

fn chromium_manifest(exe: &Path) -> Value {
    json!({
        "name": HOST_NAME,
        "description": DESCRIPTION,
        "path": exe,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/")],
    })
}

fn firefox_manifest(exe: &Path) -> Value {
    json!({
        "name": HOST_NAME,
        "description": DESCRIPTION,
        "path": exe,
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    })
}

fn write_if_changed(path: &Path, manifest: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(manifest)?;
    if std::fs::read(path).ok().as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rajada_queue::write_atomic(path, &bytes)
}

/// Windows: manifestos na pasta de dados do app e uma chave por navegador em HKCU.
#[cfg(windows)]
pub fn register(exe: &Path, data_dir: &Path) -> io::Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const CHROMIUM_KEYS: [&str; 4] = [
        r"Software\Google\Chrome",
        r"Software\Microsoft\Edge",
        r"Software\Chromium",
        r"Software\BraveSoftware\Brave-Browser",
    ];
    let folder = data_dir.join("ponte");
    let chromium = folder.join("chromium.json");
    let firefox = folder.join("firefox.json");
    write_if_changed(&chromium, &chromium_manifest(exe))?;
    write_if_changed(&firefox, &firefox_manifest(exe))?;

    let user = RegKey::predef(HKEY_CURRENT_USER);
    // Só navegadores que já usaram este perfil (a chave do fabricante existe).
    let set = |base: &str, manifest: &Path| -> io::Result<()> {
        if user.open_subkey(base).is_err() {
            return Ok(());
        }
        let (key, _) = user.create_subkey(format!(r"{base}\NativeMessagingHosts\{HOST_NAME}"))?;
        let value = manifest.to_string_lossy().into_owned();
        if key.get_value::<String, _>("").ok().as_deref() != Some(value.as_str()) {
            key.set_value("", &value)?;
        }
        Ok(())
    };
    // Uma falha num navegador não impede os outros; devolve a primeira.
    let results: Vec<io::Result<()>> = CHROMIUM_KEYS
        .iter()
        .map(|base| set(base, &chromium))
        .chain(std::iter::once(set(r"Software\Mozilla", &firefox)))
        .collect();
    results.into_iter().collect()
}

/// Linux: um arquivo na pasta de cada navegador que já existe no perfil.
#[cfg(target_os = "linux")]
pub fn register(exe: &Path, _data_dir: &Path) -> io::Result<()> {
    const CHROMIUM_DIRS: [&str; 5] = [
        "google-chrome",
        "chromium",
        "microsoft-edge",
        "BraveSoftware/Brave-Browser",
        "vivaldi",
    ];
    let file = format!("{HOST_NAME}.json");
    if let Some(config) = dirs::config_dir() {
        for browser in CHROMIUM_DIRS {
            let base = config.join(browser);
            if base.is_dir() {
                write_if_changed(
                    &base.join("NativeMessagingHosts").join(&file),
                    &chromium_manifest(exe),
                )?;
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        let mozilla = home.join(".mozilla");
        if mozilla.is_dir() {
            write_if_changed(
                &mozilla.join("native-messaging-hosts").join(&file),
                &firefox_manifest(exe),
            )?;
        }
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn register(_exe: &Path, _data_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_allow_only_the_rajada_extension() {
        let exe = Path::new(r"C:\Programas\Rajada\Rajada.exe");
        let chrome = chromium_manifest(exe);
        assert_eq!(chrome["name"], HOST_NAME);
        assert_eq!(chrome["path"], r"C:\Programas\Rajada\Rajada.exe");
        assert_eq!(
            chrome["allowed_origins"],
            json!([format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/")])
        );
        assert_eq!(
            firefox_manifest(exe)["allowed_extensions"],
            json!([FIREFOX_EXTENSION_ID])
        );
    }

    #[test]
    fn rewrites_only_when_content_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("m.json");
        write_if_changed(&path, &json!({"a": 1})).unwrap();
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        write_if_changed(&path, &json!({"a": 2})).unwrap();
        assert_ne!(
            std::fs::read(&path).unwrap(),
            serde_json::to_vec_pretty(&json!({"a": 1})).unwrap()
        );
        write_if_changed(&path, &json!({"a": 2})).unwrap();
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() >= first);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\n  \"a\": 2\n}");
    }
}
