; Rajada — ajustes do instalador do Windows (NSIS).
; O modelo do Tauri inclui este arquivo antes de montar as telas (tauri.conf.json:
; bundle.windows.nsis.installerHooks). A história do nome abre na tela de boas-vindas e
; fecha na tela final.

!define MUI_WELCOMEPAGE_TITLE "Rajada: uma história de vento"
!define MUI_WELCOMEPAGE_TITLE_3LINES
!define MUI_WELCOMEPAGE_TEXT "Sabe aquela rajada de vento que chega de repente, forte, e leva tudo junto? Foi dela que este programa tirou o nome.$\r$\n$\r$\nUm download não precisa vir num fio fino e lento. Ele pode chegar como uma rajada: em vários pedaços ao mesmo tempo, cada um soprando uma parte do arquivo até o seu computador.$\r$\n$\r$\nO Rajada nasceu para dar à comunidade de software livre um gerenciador de downloads atual e eficiente, feito com o que há de mais novo em tecnologia.$\r$\n$\r$\nClique em Próximo para continuar."

!macro NSIS_HOOK_PREFINISHPAGE
  !define MUI_FINISHPAGE_TITLE "O vento já está soprando"
  !define MUI_FINISHPAGE_TITLE_3LINES
  !define MUI_FINISHPAGE_TEXT "O Rajada está instalado e pronto para soprar.$\r$\n$\r$\nPor dentro, ele é feito em Rust, uma linguagem moderna, rápida e segura, com Tauri, que deixa o programa leve. O código é livre, sob a licença Apache 2.0: qualquer pessoa pode usar, estudar, melhorar e compartilhar.$\r$\n$\r$\nFeito por devmiqueias, para a comunidade."
!macroend

; Ao desinstalar, tira a ponte com os navegadores (o próprio Rajada a registra ao abrir)
; e as pastas dela. Downloads e configurações seguem a escolha da tela de desinstalação.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\app.rajada.ponte"
  DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\app.rajada.ponte"
  DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\app.rajada.ponte"
  DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\app.rajada.ponte"
  DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\app.rajada.ponte"
  RMDir /r "$APPDATA\app.rajada.downloads\ponte"
  RMDir /r "$APPDATA\app.rajada.downloads\pedidos"
!macroend
