# NioTranslate

NioTranslate is a Windows translation panel that sits at the right edge of the screen. Press `Alt+Shift+D`, paste a passage, and choose the language to translate it into. The result appears below the input, in the same panel.

## Overview

The panel stays above other windows. `Alt+K` expands or collapses it; `Alt+Shift+D` opens it with the text field focused. Both shortcuts can be changed in Settings.

Before translating, open Settings and enter the base URL, model name, and API key for a provider that supports the OpenAI Chat Completions format. Submitting a passage sends it to that provider. The app does not run a translation model locally.

## Project site

[View the NioTranslate project site](https://niotranslate-landing.vercel.app/).

![NioTranslate landing page with the translation panel displaying a sample input and output](docs/images/niotranslate-landing.jpg)

*Figure 1. Landing page preview. The web demo uses sample translations and makes no API calls; it is not a test of the Windows application.*

## Implementation

| Component | Responsibility |
| --- | --- |
| [Window and shortcut handling](src/windows.rs) | Positions the overlay, opens Settings, and registers the global shortcuts. |
| [Translation client](src/translator.rs) | Sends the passage and target language to the configured endpoint and reads the response. |
| [Settings store](src/settings.rs) | Saves local preferences and protects the saved API key with Windows DPAPI. |
| [Interface](ui/) | Renders the panel and Settings in a Tauri 2 webview. The HTML, CSS, and JavaScript are bundled directly; there is no frontend build step. |

## Reproduce the build

On Windows, install the Rust MSVC toolchain, Microsoft C++ Build Tools with the Windows SDK, and the Microsoft Edge WebView2 Runtime. From the repository root:

```powershell
cargo build --locked
cargo test --locked
```

The default debug build writes `target/debug/aidonotch-rust.exe`. The executable retains the original Cargo package name; the window title is **NioTranslate**. No API key is needed to build or run the tests.

## Validation

The Windows debug build and both Rust unit tests passed with the locked dependencies already cached (`cargo build --locked --offline -j 2` and `cargo test --locked --offline -j 2`). The tests cover equivalent shortcut spellings, blank bindings, and malformed keys. No live translation service was contacted.

## Limitations

This snapshot is distributed as source, not as an installer. It does not establish translation quality or latency for any provider. The edge-hover interaction under development is not part of this snapshot.
