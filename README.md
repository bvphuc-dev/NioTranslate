# NioTranslate

NioTranslate is a small Windows utility for translating text without leaving what you're reading. Its native Rust panel opens at the right edge of the screen, and its cat icon lives in the Windows notification area.

## Quick start

This repository contains **source code only**, not an installer or an EXE. Build the [native Windows x64 app](#build-the-native-windows-app) below and run the resulting `niotranslate-native.exe`.

1. Look for the **cat icon** near the Windows clock. If Windows hides it, click the **^** to show hidden icons.
2. Move the pointer to the middle of the screen's right edge and click **文/A**, or press **Alt+Shift+D** with the default shortcut. Use the tray menu's **Cài đặt** (Settings) item to configure a provider before translating.
3. To quit completely, right-click the cat icon and choose **Thoát app**, or choose **Thoát ứng dụng** in Settings. The **×** on the panel only closes or hides that window.

## Translation provider and API key

NioTranslate doesn't supply an API key or run a translation model locally. In **Cài đặt**, enter the Base URL, model ID and your own API key for a provider that supports OpenAI-compatible Chat Completions, then save.

For **Fosta**, use Base URL `https://codex.fosta.app/v1` and model `gpt-6.2-sol`. If you leave the model blank when using that Base URL, the app selects Sol. Enter your Fosta key in the app, not in an issue, commit or chat message. The app protects the saved key using Windows DPAPI. When you request a translation, the app sends the text to the provider you configured.

## Project site

[View the NioTranslate project site](https://translate.vphuczz.tech/).

![NioTranslate landing page with the translation panel displaying a sample input and output](docs/images/niotranslate-landing.jpg)

*Figure 1. Landing page preview. The web demo uses sample translations and makes no API calls; it is not a test of the Windows application.*

The landing page is plain HTML, CSS and JavaScript in [`website/`](website/). To preview it locally, serve that directory over HTTP (for example, run `python -m http.server 8000 --bind 127.0.0.1 --directory website` from the repository root and visit `http://127.0.0.1:8000/`).

## Build the native Windows app

On Windows x64, install the Rust MSVC toolchain and Microsoft C++ Build Tools with the Windows SDK. Run these commands from the repository root in a PowerShell session with those build tools available:

```powershell
cargo build --manifest-path native/Cargo.toml --target x86_64-pc-windows-msvc --release --locked
cargo test --manifest-path native/Cargo.toml --target x86_64-pc-windows-msvc --locked
```

By default, the release binary is written to `native/target/x86_64-pc-windows-msvc/release/niotranslate-native.exe`. You don't need an API key to build or run the tests. The native application does not use WebView2.

| Component | Source |
| --- | --- |
| Native panel and composer | [`native/src/rail.rs`](native/src/rail.rs), [`native/src/composer.rs`](native/src/composer.rs) |
| Windows notification area and global shortcuts | [`native/src/tray.rs`](native/src/tray.rs), [`native/src/hotkeys.rs`](native/src/hotkeys.rs) |
| Settings and translation client | [`native/src/settings.rs`](native/src/settings.rs), [`native/src/translator.rs`](native/src/translator.rs) |

## Scope

The native app translates **text**. Image translation and OCR work are separate experiments and are not part of this native build. The older Tauri source in [`src/`](src/) and [`ui/`](ui/) is retained for reference; build [`native/`](native/) for the current Windows app.
