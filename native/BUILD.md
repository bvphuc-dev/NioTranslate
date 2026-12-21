# Build the native Windows x64 app

The current bundled build uses the Rust GNU target, not Electron, Tauri,
WebView2 or Microsoft C++ Build Tools. The checked-in legacy MSVC/portable
instructions describe a separate manual-provider development configuration.
This guide does not authorize a release or supply credentials.

## Desktop app

On Debian Linux amd64, use Rust 1.100.0 with the
`x86_64-pc-windows-gnu` standard library and Debian Trixie MinGW-w64
x86-64 POSIX: GCC/G++ 14.2.0-19+27+b1, Binutils 2.44-3+12+b1 and
MinGW-w64 headers 12.0.0-5. The exact [Rust](build-pins/RUST-COMPONENT-PINS.sha256)
and [MinGW](build-pins/MINGW-DEBIAN-PINS.tsv) package pins refer to the
[official Rust distribution](https://static.rust-lang.org/dist/) and
[Debian archive](https://deb.debian.org/debian/). Fetch dependencies using
`cargo fetch --locked --target x86_64-pc-windows-gnu` before building offline.

From `native/`, with those tools in `PATH` and an absolute private work
directory in `WORKROOT`:

```sh
export CC_x86_64_pc_windows_gnu="$(command -v x86_64-w64-mingw32-gcc-posix)"
export CXX_x86_64_pc_windows_gnu="$(command -v x86_64-w64-mingw32-g++-posix)"
export AR_x86_64_pc_windows_gnu="$(command -v x86_64-w64-mingw32-ar)"
export RANLIB_x86_64_pc_windows_gnu="$(command -v x86_64-w64-mingw32-ranlib)"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$CC_x86_64_pc_windows_gnu"
export NIOTRANSLATE_WINDRES="$(command -v x86_64-w64-mingw32-windres)"
cat > "$WORKROOT/niotranslate-windres" <<'SH'
#!/bin/sh
exec "$NIOTRANSLATE_WINDRES" --preprocessor "$CC_x86_64_pc_windows_gnu" \
  --preprocessor-arg=-E --preprocessor-arg=-xc-header \
  --preprocessor-arg=-DRC_INVOKED "$@"
SH
chmod +x "$WORKROOT/niotranslate-windres"
export WINDRES="$WORKROOT/niotranslate-windres"
export CARGO_TARGET_DIR="$WORKROOT/target"
export RUSTFLAGS="-C target-feature=+crt-static -C link-arg=-static-libgcc -C link-arg=-Wl,--no-insert-timestamp --remap-path-prefix=$(pwd -P)=/niotranslate-gnu-build/source"
cargo check --locked --offline --target x86_64-pc-windows-gnu --features public-prototype --tests
cargo build --locked --offline --release --target x86_64-pc-windows-gnu --features public-prototype
```

The release app is `$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/niotranslate-native.exe`.
To select a managed translation endpoint, set `NIOTRANSLATE_PUBLIC_PROXY_ORIGIN`
to the authorized public HTTPS origin before compiling. This is an origin
only, **not** an API key; never include a key in this build. The feature
`public-prototype` is the historical name of the managed desktop mode,
with app-relative OCR. A build without a reachable compatible origin does
not establish live translation. Test compilation does not execute Windows tests.

The ignored composer exercise writes a **synthetic** result only when
explicitly run in a native Windows test session with an existing, ordinary
absolute `NIO_COMPOSER_TEST_OUTPUT_DIR`. It refuses reused output and
does not capture the real desktop.

## OCR engine and models

Use the verified [Tesseract 5.5.5](https://codeload.github.com/tesseract-ocr/tesseract/tar.gz/refs/tags/5.5.5)
archive SHA-256 `b02cf6f37cfc95be5bf7e4b2d39e51997b1ac41f7beb4e2bd16777bb67561c79`
and [Leptonica 1.87.0](https://codeload.github.com/DanBloomberg/leptonica/tar.gz/refs/tags/1.87.0)
archive SHA-256 `fa2b40c5caea96d1bb93a97486262aed8731b69ce25a84a6bf5d25323e33f631`.
Obtain CMake 3.31.6 and Ninja 1.12.1 using the
[Debian host pins](build-pins/DEBIAN-HOST-OCR-PINS.sha256). Apply the
[two-hunk patch](ocr/patches/tesseract-5.5.5-windows-gnu.patch) to the
unpacked Tesseract root `CMakeLists.txt` using it as the explicit patch
destination. This only skips an explicitly disabled TIFF probe and uses the
case-sensitive GNU Winsock import name. Source license and change notice:
[installer/NOTICE.txt](installer/NOTICE.txt).

Use a CMake toolchain with
`CMAKE_SYSTEM_NAME=Windows`, `CMAKE_SYSTEM_PROCESSOR=x86_64` and the
same POSIX GCC/G++, ar, ranlib and windres above. Select Windows sysroot and
a separate stage as find roots (programs on host; include/library/package
from target roots only). Use Ninja Release, `BUILD_SHARED_LIBS=OFF`,
`-O2 -DNDEBUG -ffile-prefix-map=$WORKROOT=.`, and fresh build trees. Keep
the native package registry disabled; do not run Windows probes in Linux.

1. Configure Leptonica with `SW_BUILD=OFF`, `BUILD_PROG=OFF`, and
   `ENABLE_ZLIB`, `ENABLE_PNG`, `ENABLE_GIF`, `ENABLE_JPEG`,
   `ENABLE_TIFF`, `ENABLE_WEBP` and `ENABLE_OPENJPEG` all off.
   Build and install to a private stage with `CMAKE_INSTALL_LIBDIR=lib`.
2. Point Tesseract's `Leptonica_DIR` to the stage's
   `lib/cmake/leptonica`. Disable `BUILD_TRAINING_TOOLS`,
   `BUILD_TESTS`, `ENABLE_CCACHE`, `ENABLE_NATIVE`, `OPENMP_BUILD`,
   `USE_SYSTEM_ICU`, `INSTALL_CONFIGS`, `ENABLE_PRECOMPILED_HEADERS`
   and `ENABLE_NINJA_POOL`; enable `GRAPHICS_DISABLED`,
   `DISABLED_LEGACY_ENGINE`, `DISABLE_TIFF`, `DISABLE_ARCHIVE` and
   `DISABLE_CURL`. Build target `tesseract` with
   `SOURCE_DATE_EPOCH=1743465600` and linker flags
   `-static -static-libgcc -static-libstdc++ -Wl,--strip-all,--no-insert-timestamp,--no-undefined`.
   Strip at link time, not with an extra post-build tool.
3. Inspect the selected engine with the MinGW objdump: it must be a Windows
   AMD64 console executable with only inbox KERNEL32 and msvcrt imports, no
   DLL companions or delay imports. Put it at `ocr/tesseract.exe` next to
   `ocr/tessdata/`, relative to the delivered desktop executable.
4. Use all seven recognition models in [the pin table](build-pins/TESSDATA-FAST-7.tsv).
   Each row records an immutable upstream revision, complete model byte count,
   SHA-256 and license digest. From `https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/<revision>/`,
   download `<language>.traineddata` and `LICENSE`. Install them under the
   matching model and license paths below. Check the byte count and SHA-256;
   a successful HTTP response alone is not proof of a complete model. The
   generator refuses a missing, extra, truncated or substituted model, and
   checks the license bytes for each language before issuing a fingerprint.
   Do not add orientation data or other engines to the reviewed seven-language payload.

## Local installer assembly

The source-only repo ships no executables or language model binaries. In an
external staging directory, verify and stage exactly:

```text
NioTranslate.exe
NOTICE.txt
ocr/tesseract.exe
ocr/tessdata/chi_sim.traineddata
ocr/tessdata/eng.traineddata
ocr/tessdata/fra.traineddata
ocr/tessdata/jpn.traineddata
ocr/tessdata/kor.traineddata
ocr/tessdata/rus.traineddata
ocr/tessdata/spa.traineddata
ocr/licenses/tesseract.txt
ocr/licenses/tesseract-AUTHORS
ocr/licenses/leptonica.txt
ocr/licenses/chi_sim.traineddata.txt
ocr/licenses/eng.traineddata.txt
ocr/licenses/fra.traineddata.txt
ocr/licenses/jpn.traineddata.txt
ocr/licenses/kor.traineddata.txt
ocr/licenses/rus.traineddata.txt
ocr/licenses/spa.traineddata.txt
```

Use the built desktop release under name `NioTranslate.exe`, the reviewed
[aggregate notice](installer/NOTICE.txt), upstream Tesseract LICENSE and
AUTHORS, original Leptonica license and exact model licenses from their pinned
tessdata_fast revisions. Keep build outputs and the generated include outside
both this repository and the payload. Use verified
[Debian NSIS 3.11-1](https://packages.debian.org/source/trixie/nsis),
`nsis_3.11-1_amd64.deb` SHA-256
`e6eb6ffb70f0df09e95dedb2d2cf55ad3c2679f7c2ae357d0c00cc4c83178690`
and `nsis-common_3.11-1_all.deb` SHA-256
`103a3284c1a5356efa0aba90fdfc391c3cde8e7df8726377cef0f98471584047`.
The NSIS compiler uses a Unicode x86 wrapper with a native AMD64 host gate.

First compute the deterministic staged identity, then check it independently
against the reviewed files when setting `REVIEWED_FINGERPRINT`. From
`native/` with absolute paths in
`WORKROOT` and `PAYLOAD`:

```sh
python3 installer/make_payload_include.py "$PAYLOAD"
python3 installer/make_payload_include.py "$PAYLOAD" \
  --expected-fingerprint "$REVIEWED_FINGERPRINT" \
  --output "$WORKROOT/payload.nsh"
INSTALLER_SOURCE="$(pwd -P)/installer/NioTranslate-Setup.nsi"
(
  cd "$WORKROOT"
  makensis -NOCONFIG -NOCD -WX -INPUTCHARSET UTF8 \
    "-DNIO_REVIEWED_INCLUDE=$WORKROOT/payload.nsh" -PPO "$INSTALLER_SOURCE"
)
```

`-PPO` preprocesses only. After checking the generated script and its
allowlisted files, rerun without `-PPO` in a fresh output directory for a
local installer. The content fingerprint is deterministic for identical
payload bytes across different staging paths. Independently verify the
compiler output, installed app/OCR behavior and redistribution obligations
before sharing any binary. This recipe is not proof of a byte-identical clean
rebuild, product sign-off or code signing.


### Windows installation check

The installer has one per-user Installed apps identity. Selecting another folder
does not isolate the uninstall registration. Do not uninstall or replace an
existing working copy just to test. With a known existing installation, inspect
the destination in the dialog and cancel. Perform an actual install/uninstall
acceptance only in an approved clean Windows profile or isolated VM after
checking the candidate registration scope, running-instance behavior and shared
resources. Verify the resulting executable, seven recognition models, chooser
layering and right-edge pointer behavior on the same candidate used for release.
