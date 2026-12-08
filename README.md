# Rajada

<p align="center"><strong>Português</strong> · <a href="README.en.md">English</a> · <a href="README.es.md">Español</a></p>

Gerenciador de downloads livre, rápido e atual, para Windows (e, em breve, Linux).

O nome vem das rajadas de vento: um download não precisa vir num fio fino e lento. No Rajada, ele
chega em vários pedaços ao mesmo tempo, cada um soprando uma parte do arquivo até o seu computador.
O projeto nasceu para dar à comunidade de software livre um gerenciador de downloads atual e
eficiente, feito com tecnologia moderna.

<p align="center">
  <img src=".github/capturas/janela-principal.png" alt="Janela principal do Rajada: barra de ferramentas, categorias à esquerda e a lista de downloads com situação, tempo restante e velocidade" width="880">
</p>

## O que ele faz

- Baixa em vários pedaços simultâneos e redistribui o trabalho quando um pedaço termina.
- Retoma de onde parou, conferindo se o arquivo no servidor ainda é o mesmo.
- Organiza por tipo: Compactados, Documentos, Músicas, Programas, Vídeos e Outros.
- Pega os downloads do navegador sozinho (extensão para Chrome, Edge, Brave e Firefox) e percebe
  endereços de arquivos copiados.
- Pergunta onde salvar: cada download novo abre uma janelinha com o nome, o tamanho, o tipo e a
  pasta, com os botões "Começar a baixar" e "Baixar depois" (dá para desligar nas Configurações).
- Baixa vídeos de streaming (HLS, `.m3u8`) e grava lives: a extensão mostra os vídeos da página
  com os botões "Baixar" e "Gravar", e a gravação mostra o tempo e o tamanho até você clicar em
  "Parar gravação". Escolhe a qualidade e converte para MP4 quando o
  [FFmpeg](https://ffmpeg.org/) está instalado. Vídeos protegidos (DRM, criptografados) não são
  baixados.
- Agendador, limite de velocidade e avisos ao terminar; fica na bandeja sem atrapalhar.

## Telas

**Novo download.** Cada download que chega (do navegador, colado ou copiado) pergunta onde salvar:

<p align="center">
  <img src=".github/capturas/novo-download.png" alt="Janelinha Novo download com endereço, tamanho, tipo, campo Salvar como e os botões Cancelar, Baixar depois e Começar a baixar" width="520">
</p>

**Configurações** (pasta, velocidade, agendador, detector e avisos) e **Sobre o Rajada**:

<p align="center">
  <img src=".github/capturas/configuracoes.png" alt="Painel de Configurações aberto ao lado da lista de downloads" width="430">
  <img src=".github/capturas/sobre.png" alt="Janelinha Sobre o Rajada com a história do nome, a licença e os links para GitHub, LinkedIn e código-fonte" width="430">
</p>

**Instalador.** Conta de onde veio o nome:

<p align="center">
  <img src=".github/capturas/instalador.png" alt="Tela de boas-vindas do instalador: Rajada, uma história de vento" width="503">
</p>

## Instalar

Baixe o instalador `Rajada_<versão>_x64-setup.exe` na
[versão mais recente](https://github.com/devmiqueias/rajada/releases/latest) e abra-o. Ele instala só para o seu usuário, sem pedir senha de administrador. A extensão do
navegador está na pasta [`extension`](extension) (veja o [guia](extension/LEIA-ME.md)).

Para os vídeos saírem em MP4, instale o [FFmpeg](https://ffmpeg.org/) (opcional). No Windows, abra o
PowerShell e rode `winget install ffmpeg`. Sem ele, os vídeos ficam em `.ts`, que abrem no VLC e no
player do Windows.

## Feito com

[Rust](https://www.rust-lang.org/) e [Tauri 2](https://tauri.app/). Para compilar:

```
cargo test --workspace
cd app/src-tauri
npx @tauri-apps/cli@2.13.0 build --bundles nsis
```

## Assinatura de código

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
Veja a [política de assinatura de código](CODE_SIGNING_POLICY.md).

## Autor

Criado por **devmiqueias**: [GitHub](https://github.com/devmiqueias) ·
[LinkedIn](https://www.linkedin.com/in/miqueias-brandao/). Sugestões e contribuições são bem-vindas
na aba Issues deste repositório.

## Licença

Copyright 2026 devmiqueias. Distribuído sob a [Licença Apache 2.0](LICENSE).
