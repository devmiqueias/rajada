# Rajada

Gerenciador de downloads livre, rápido e atual, para Windows (e, em breve, Linux).

O nome vem das rajadas de vento: um download não precisa vir num fio fino e lento. No Rajada, ele
chega em vários pedaços ao mesmo tempo, cada um soprando uma parte do arquivo até o seu computador.
O projeto nasceu para dar à comunidade de software livre um gerenciador de downloads atual e
eficiente, feito com tecnologia moderna.

## O que ele faz

- Baixa em vários pedaços simultâneos e redistribui o trabalho quando um pedaço termina.
- Retoma de onde parou, conferindo se o arquivo no servidor ainda é o mesmo.
- Organiza por tipo: Compactados, Documentos, Músicas, Programas, Vídeos e Outros.
- Pega os downloads do navegador (extensão para Chrome, Edge, Brave e Firefox) e percebe endereços
  de arquivos copiados.
- Agendador, limite de velocidade e avisos ao terminar; fica na bandeja sem atrapalhar.

## Instalar

Baixe o instalador `Rajada_<versão>_x64-setup.exe` na página de versões (Releases) deste repositório
e abra-o. Ele instala só para o seu usuário, sem pedir senha de administrador. A extensão do
navegador está na pasta [`extension`](extension) (veja o [guia](extension/LEIA-ME.md)).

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

## Licença

Copyright 2026 devmiqueias. Distribuído sob a [Licença Apache 2.0](LICENSE).
