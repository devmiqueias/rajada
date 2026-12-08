# Extensão do Rajada

Faz o navegador passar os downloads para o Rajada. Funciona no Chrome, Edge, Brave
e Firefox, no Windows e no Linux.

## Antes de tudo

Abra o Rajada uma vez. Ao abrir, ele se apresenta aos navegadores (no perfil do seu
usuário, sem pedir senha de administrador).

## Instalar (enquanto a extensão não está nas lojas)

**Chrome, Edge ou Brave**

1. Abra `chrome://extensions` (no Edge: `edge://extensions`).
2. Ligue o **Modo do desenvolvedor**.
3. Clique em **Carregar sem compactação** e escolha esta pasta (`extension`).

**Firefox**

1. Abra `about:debugging#/runtime/this-firefox`.
2. Clique em **Carregar extensão temporária** e escolha o arquivo `manifest.json` desta pasta.
   (No Firefox comum ela some ao fechar o navegador; a versão permanente virá assinada.)

Depois de instalar, feche e abra o navegador uma vez.

## Como usa

- Todo download que o navegador começar vai para o Rajada. Se o Rajada não estiver
  instalado ou não responder, o navegador continua baixando sozinho, como antes.
- Botão direito num link → **Baixar com o Rajada**.
- Vídeos e lives: quando a página toca um vídeo de streaming, o ícone da extensão mostra um
  número. Clique nele e escolha **Baixar** (vídeo gravado) ou **Gravar** (live). Vídeos
  protegidos (Netflix, Globoplay e parecidos) não são baixados.
- No ícone do Rajada na barra do navegador dá para desligar a captura automática.

## Privacidade

A extensão só conversa com o Rajada do seu computador. Para downloads que exigem
login, ela entrega ao Rajada os cookies do site do arquivo. No caminho eles passam
por um arquivo na pasta de dados do seu usuário, apagado assim que o Rajada o lê; o
Rajada usa esses cookies só naquele download e não os guarda na lista salva.

## Para quem desenvolve

- Identidade fixa no Chrome/Edge: `glkmlmjbabmpgfnebnlgihgnkoidfbjf` (campo `key` do
  `manifest.json`, só a chave pública). No Firefox: `rajada@rajada.app`.
- Ponte: host nativo `app.rajada.ponte`, que é o próprio executável do Rajada
  (`app/src-tauri/src/ponte.rs`); o registro fica em `app/src-tauri/src/registro.rs`.
