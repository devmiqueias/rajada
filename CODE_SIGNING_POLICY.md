# Política de assinatura de código / Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

Assinatura de código gratuita oferecida pela [SignPath.io](https://about.signpath.io/), com certificado da [SignPath Foundation](https://signpath.org/).

## O que é assinado / What is signed

Somente o instalador do Windows (`Rajada_<versão>_x64-setup.exe`) gerado a partir deste repositório
pelo fluxo [`.github/workflows/instalador-windows.yml`](.github/workflows/instalador-windows.yml), em
máquinas do próprio GitHub. Nenhum arquivo montado à mão ou fora desse fluxo é assinado.

Only the Windows installer built from this repository by the workflow above, on GitHub-hosted
runners, is signed. Nothing built manually or outside that workflow is signed.

## Equipe e funções / Team roles

| Função / Role | Pessoas / Members |
|---|---|
| Autores e revisores (committers and reviewers) | [devmiqueias](https://github.com/devmiqueias) |
| Aprovadores de assinatura (approvers) | [devmiqueias](https://github.com/devmiqueias) |

Toda pessoa com essas funções usa verificação em duas etapas no GitHub e na SignPath.
Every member uses multi-factor authentication on GitHub and SignPath.

Cada pedido de assinatura é aprovado manualmente por um aprovador, que confere se ele veio de uma
versão publicada (etiqueta `v*`) deste repositório.
Each signing request is manually approved after checking that it comes from a tagged release.

## Privacidade / Privacy policy

O Rajada não coleta nem envia dados sobre você. Ele só se conecta aos endereços que você mandou
baixar, ou que o seu navegador entregou a ele pela extensão do Rajada. A extensão conversa apenas com
o Rajada instalado no mesmo computador. Não há telemetria, propaganda nem conta de usuário.

This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it: it only connects to the download
addresses the user asks for (typed, copied, or handed over by the user's browser through the Rajada
extension). There is no telemetry, advertising, or user account.

## Licença / License

[Apache 2.0](LICENSE).
