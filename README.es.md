# Rajada

<p align="center"><a href="README.md">Português</a> · <a href="README.en.md">English</a> · <strong>Español</strong></p>

Gestor de descargas libre, rápido y actual para Windows (y, muy pronto, Linux).

El nombre significa "ráfaga de viento" en portugués: una descarga no tiene por qué llegar como un
hilo fino y lento. En Rajada, llega en muchas partes al mismo tiempo, y cada una sopla un trozo
del archivo hasta tu computadora. El proyecto nació para ofrecer a la comunidad de software libre
un gestor de descargas actual y eficiente, hecho con tecnología moderna.

> Por ahora, la interfaz está en portugués de Brasil. Las traducciones son bienvenidas.

<p align="center">
  <img src=".github/capturas/janela-principal.png" alt="Ventana principal de Rajada: barra de herramientas, categorías a la izquierda y la lista de descargas con estado, tiempo restante y velocidad" width="880">
</p>

## Qué hace

- Descarga en varias partes simultáneas y reparte el trabajo de nuevo cuando una parte termina.
- Reanuda donde se quedó, comprobando que el archivo del servidor sigue siendo el mismo.
- Organiza por tipo: Comprimidos, Documentos, Música, Programas, Videos y Otros.
- Captura sola las descargas del navegador (extensión para Chrome, Edge, Brave y Firefox) y detecta
  direcciones de archivos copiadas.
- Pregunta dónde guardar: cada descarga nueva abre una ventanita con el nombre, el tamaño, el tipo y
  la carpeta, con los botones "Empezar a descargar" y "Descargar después" (se puede desactivar en la
  Configuración).
- Descarga videos de streaming (HLS, `.m3u8`) y graba transmisiones en vivo: la extensión muestra
  los videos de la página con los botones "Descargar" y "Grabar", y la grabación muestra el tiempo y
  el tamaño hasta que haces clic en "Detener grabación". Elige la calidad y convierte a MP4 cuando
  [FFmpeg](https://ffmpeg.org/) está instalado. Los videos protegidos (DRM, cifrados) no se
  descargan.
- Programador, límite de velocidad y avisos al terminar; se queda en la bandeja sin molestar.

## Capturas

**Nueva descarga.** Cada descarga que llega (del navegador, pegada o copiada) pregunta dónde guardar:

<p align="center">
  <img src=".github/capturas/novo-download.png" alt="Ventanita Nueva descarga con dirección, tamaño, tipo, el campo Guardar como y los botones Cancelar, Descargar después y Empezar a descargar" width="520">
</p>

**Configuración** (carpeta, velocidad, programador, detector y avisos) y **Acerca de Rajada**:

<p align="center">
  <img src=".github/capturas/configuracoes.png" alt="Panel de Configuración abierto junto a la lista de descargas" width="430">
  <img src=".github/capturas/sobre.png" alt="Ventanita Acerca de Rajada con la historia del nombre, la licencia y los enlaces a GitHub, LinkedIn y el código fuente" width="430">
</p>

**Instalador.** Cuenta de dónde viene el nombre:

<p align="center">
  <img src=".github/capturas/instalador.png" alt="Pantalla de bienvenida del instalador: Rajada, una historia de viento" width="503">
</p>

## Instalar

Descarga el instalador `Rajada_<versión>_x64-setup.exe` desde la
[versión más reciente](https://github.com/devmiqueias/rajada/releases/latest) y ábrelo. Se instala solo para tu usuario, sin contraseña de administrador. La
extensión del navegador está en la carpeta [`extension`](extension) (consulta la
[guía](extension/LEIA-ME.md), en portugués).

Para que los videos salgan en MP4, instala [FFmpeg](https://ffmpeg.org/) (opcional). En Windows, abre
PowerShell y ejecuta `winget install ffmpeg`. Sin él, los videos quedan en `.ts`, que se abren en VLC
y en el reproductor de Windows.

## Hecho con

[Rust](https://www.rust-lang.org/) y [Tauri 2](https://tauri.app/). Para compilar:

```
cargo test --workspace
cd app/src-tauri
npx @tauri-apps/cli@2.13.0 build --bundles nsis
```

## Firma de código

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
Consulta la [política de firma de código](CODE_SIGNING_POLICY.md).

## Autor

Creado por **devmiqueias**: [GitHub](https://github.com/devmiqueias) ·
[LinkedIn](https://www.linkedin.com/in/miqueias-brandao/). Las sugerencias y contribuciones son
bienvenidas en la pestaña Issues de este repositorio.

## Licencia

Copyright 2026 devmiqueias. Distribuido bajo la [Licencia Apache 2.0](LICENSE).
