# NioTranslate Native

Đây là bản dịch Windows x64 dùng Rust và Win32, tách khỏi bản Tauri của repo. Bản native không cần WebView2. File portable là một EXE có sẵn icon Mặt mèo; không đổi mã, thư mục build hoặc cài đặt của bản Tauri.

> **Bản hiện tại:** Xem [hướng dẫn build GNU và OCR](BUILD.md) cho bản Windows x64 đi kèm bộ cài. Phần MSVC bên dưới giữ lại cho cấu hình phát triển portable nhập nhà cung cấp thủ công.

## Build bản portable

1. Cài **Visual Studio Build Tools** với workload **Desktop development with C++**, bộ công cụ **MSVC x64/x86** và **Windows SDK**. Mở **Developer PowerShell for Visual Studio**, cấu hình x64. Kiểm tra `Get-Command rc.exe, link.exe, dumpbin.exe`. `rc.exe` phải là Windows Resource Compiler: Cargo dùng nó để nhúng icon.
2. Cài [rustup](https://rustup.rs/) và nạp toolchain đã dùng cho bản này:

   ```powershell
   rustup toolchain install 1.100.0 --profile minimal
   rustup target add --toolchain 1.100.0 x86_64-pc-windows-msvc
   ```

3. Từ root repo, chạy:

   ```powershell
   .\native\build-portable.ps1
   ```

   Dùng `-Offline` nếu toolchain và tất cả crate trong `Cargo.lock` đã nằm trong cache. Không cần Fosta, API key hoặc cài đặt người dùng để build/test.

Nếu Developer PowerShell chưa có trong Start, có thể tìm bản Visual Studio đã cài bằng `vswhere` rồi bật môi trường x64:

```powershell
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Chưa cài Visual Studio Build Tools C++ x64.' }
& (Join-Path $vs 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
Get-Command rc.exe, link.exe, dumpbin.exe
```

Script chạy test khóa theo `Cargo.lock`, rồi build MSVC x64 với `-C target-feature=+crt-static`. `dumpbin /dependents` chặn đóng gói nếu EXE vẫn nhập VC/UCRT động. Kết quả nằm trong `native/target/portable/<12-ký-tự-SHA>/NioTranslate.exe` cùng file `.sha256`; không đè file khác. Script không mở app, không tạo shortcut và không đổi thiết lập Windows. Khác MSVC/SDK có thể cho SHA khác; đừng dùng một hash cũ để xác nhận build mới.

Muốn chạy riêng suite test:

```powershell
rustup run 1.100.0 cargo test --manifest-path native/Cargo.toml --locked --target x86_64-pc-windows-msvc --bin niotranslate-native
```

## Chạy và cấu hình

- Mở đúng `NioTranslate.exe` của bản native. Không cần trình cài đặt. Icon Mặt mèo xuất hiện ở vùng thông báo Windows và có thể nằm trong menu `^`. Bấm trái để mở thanh dịch; bấm phải để mở Cài đặt hoặc Thoát app. Dấu X trên thanh chỉ ẩn thanh, không thoát tiến trình.
- Phím mặc định: `Alt+K` mở/ẩn thanh, `Alt+Shift+D` mở ô dịch. Nếu đã bị app khác dùng, vẫn có thể mở bằng icon khay.
- Dịch trực tuyến gửi văn bản đến endpoint HTTPS đã cấu hình. Không kèm API key. Nếu dùng Fosta, model mặc định `gpt-6.2-sol` chỉ điền khi Base URL đúng và ô Model còn trống; cấu hình còn lại do người dùng chọn và phí do nhà cung cấp tính. Không tái sử dụng khóa của nhà cung cấp khác.
- Bản native dùng hồ sơ riêng `%LOCALAPPDATA%\NioTranslateNativePreview`; khóa lưu bằng Windows DPAPI cho tài khoản Windows đang chạy. Chuyển EXE sang máy khác không chuyển hồ sơ hay khóa. Không đính kèm file cài đặt thực tế khi báo lỗi.

`assets/niotranslate-app.rc` và `assets/niotranslate-cat-01.ico` đi cùng build; file `assets/niotranslate-cat-01-rail.rgba` (32 × 32 RGBA) là hình mèo riêng dùng trong thanh. Giữ cả ba khi copy crate.

[Microsoft: Developer PowerShell](https://learn.microsoft.com/en-us/visualstudio/ide/reference/command-prompt-powershell) · [Windows Resource Compiler](https://learn.microsoft.com/en-us/windows/win32/menurc/resource-compiler) · [Rust: liên kết C runtime](https://doc.rust-lang.org/reference/linkage.html#static-and-dynamic-c-runtimes)
An existing rustup toolchain can be selected with the script option -Toolchain stable (or another installed name). The verified Rust version for this build is 1.100.0.
