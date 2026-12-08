# Rajada

<p align="center"><a href="README.md">Português</a> · <strong>English</strong> · <a href="README.es.md">Español</a></p>

A free, fast and modern download manager for Windows (Linux coming soon).

The name means "gust of wind" in Portuguese: a download does not have to arrive as a thin, slow
trickle. In Rajada, it arrives in many pieces at the same time, each one blowing part of the file
to your computer. The project was born to give the free software community an up-to-date,
efficient download manager built with modern technology.

> The interface is currently in Brazilian Portuguese. Translations are welcome.

<p align="center">
  <img src=".github/capturas/janela-principal.png" alt="Rajada main window: toolbar, categories on the left and the download list with status, time left and speed" width="880">
</p>

## What it does

- Downloads in several simultaneous pieces and rebalances the work when a piece finishes.
- Resumes where it stopped, checking that the file on the server is still the same.
- Sorts by type: Archives, Documents, Music, Programs, Videos and Other.
- Catches browser downloads automatically (extension for Chrome, Edge, Brave and Firefox) and
  notices copied file addresses.
- Asks where to save: each new download opens a small window with the name, size, type and folder,
  with "Start download" and "Download later" buttons (can be turned off in Settings).
- Downloads streaming videos (HLS, `.m3u8`) and records live streams: the extension lists the
  videos on the page with "Download" and "Record" buttons, and a recording shows its time and size
  until you click "Stop recording". Picks the quality and converts to MP4 when
  [FFmpeg](https://ffmpeg.org/) is installed. Protected videos (DRM, encrypted) are not downloaded.
- Scheduler, speed limit and notifications when done; stays in the system tray out of your way.

## Screenshots

**New download.** Every incoming download (from the browser, pasted or copied) asks where to save:

<p align="center">
  <img src=".github/capturas/novo-download.png" alt="New download window with address, size, type, a Save as field and the Cancel, Download later and Start download buttons" width="520">
</p>

**Settings** (folder, speed, scheduler, detector and notifications) and **About Rajada**:

<p align="center">
  <img src=".github/capturas/configuracoes.png" alt="Settings panel open next to the download list" width="430">
  <img src=".github/capturas/sobre.png" alt="About Rajada window with the story of the name, the license and links to GitHub, LinkedIn and the source code" width="430">
</p>

**Installer.** Tells where the name came from:

<p align="center">
  <img src=".github/capturas/instalador.png" alt="Installer welcome screen: Rajada, a story of wind" width="503">
</p>

## Install

Download the `Rajada_<version>_x64-setup.exe` installer from the
[latest release](https://github.com/devmiqueias/rajada/releases/latest) and open it. It installs for your user only, with no administrator password. The browser extension is
in the [`extension`](extension) folder (see the [guide](extension/LEIA-ME.md), in Portuguese).

For videos to come out as MP4, install [FFmpeg](https://ffmpeg.org/) (optional). On Windows, open
PowerShell and run `winget install ffmpeg`. Without it, videos stay as `.ts`, which play in VLC and
the Windows player.

## Built with

[Rust](https://www.rust-lang.org/) and [Tauri 2](https://tauri.app/). To build:

```
cargo test --workspace
cd app/src-tauri
npx @tauri-apps/cli@2.13.0 build --bundles nsis
```

## Code signing

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
See the [code signing policy](CODE_SIGNING_POLICY.md).

## Author

Created by **devmiqueias**: [GitHub](https://github.com/devmiqueias) ·
[LinkedIn](https://www.linkedin.com/in/miqueias-brandao/). Suggestions and contributions are
welcome in this repository's Issues tab.

## License

Copyright 2026 devmiqueias. Distributed under the [Apache License 2.0](LICENSE).
