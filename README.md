# NioTranslate

NioTranslate là ứng dụng Windows viết bằng Rust để dịch nhanh văn bản và chữ trên màn hình. Ứng dụng chạy ở khay hệ thống và mở thanh công cụ từ mép phải màn hình. Bản đóng gói dùng giao diện Windows gốc, không cần WebView2.

## Bắt đầu

- **Dành cho người dùng Windows:** xem [trang giới thiệu NioTranslate](https://translate.vphuczz.tech). Kho GitHub này chứa **mã nguồn**, không đính kèm bộ cài, EXE hay các tệp mô hình OCR. Bản sửa giao diện mới đã được biên dịch cho Windows x64 nhưng chưa qua lượt chạy xác nhận trên Windows thật.
- **Dành cho người build:** làm theo [hướng dẫn build và đóng gói](native/BUILD.md). Biên dịch ứng dụng và chuẩn bị bộ OCR là hai bước riêng.

Sau khi mở ứng dụng, tìm biểu tượng mèo gần đồng hồ Windows. Nếu chưa thấy, bấm mũi tên **^** để hiện biểu tượng ẩn. Rê chuột vào nút ở giữa mép phải màn hình để mở thanh công cụ. Nếu thanh không hiện, dùng **Alt+K** hoặc bấm biểu tượng mèo.

| Phím mặc định | Tác vụ |
| --- | --- |
| **Alt+K** | Mở hoặc thu thanh công cụ |
| **Alt+Shift+D** | Mở cửa sổ dịch văn bản |
| **Alt+Shift+S** | Mở hộp chọn ngôn ngữ ảnh chụp |

Có thể đổi phím tắt và bật **Khởi động cùng Windows** trong **Cài đặt**. Nút **×** chỉ đóng cửa sổ. Để thoát hẳn, bấm phải biểu tượng mèo rồi chọn **Thoát app**.

## Dịch văn bản

1. Mở cửa sổ dịch, nhập hoặc dán chữ vào ô **Văn bản**. Khi dán, ứng dụng lấy chữ thô, không mang màu, phông hay nền từ nơi sao chép.
2. Đặt tiếng đích ở ô **Dịch sang**. Tiếng Việt là mặc định; bạn có thể đổi ngôn ngữ mặc định bằng danh sách trong **Cài đặt**.
3. Bấm **Dịch** hoặc **Enter**. Dùng **Shift+Enter** để xuống dòng, hoặc **Ctrl+A** trong ô nhập để chọn toàn bộ rồi xóa.
4. Bấm **Sao chép** để lấy bản dịch. Nút **Hiện bản gốc** / **Hiện bản dịch** đổi phần đang xem.

## Dịch chữ trên màn hình (OCR)

OCR là bước biến chữ trong ảnh thành văn bản có thể dịch. Tính năng chỉ chụp khi bạn chủ động yêu cầu, không tự quét màn hình.

1. Bấm **Alt+Shift+S** hoặc chọn **Dịch màn hình** từ khay hệ thống.
2. Trong hộp **Ngôn ngữ ảnh chụp**, chọn tiếng của chữ trong ảnh. Mặc định là **Trung giản thể + Anh**. Có thể chọn riêng **Anh, Trung giản thể, Hàn, Nhật, Nga, Pháp hoặc Tây Ban Nha**. Lựa chọn này chỉ dùng cho lần chụp đó; đây không phải chế độ tự nhận diện.
3. Bấm **Chụp vùng**, rồi kéo khoanh đúng phần có chữ. Bấm **Hủy** ở hộp chọn hoặc **Esc** khi đang khoanh để dừng mà không gửi yêu cầu dịch.
4. NioTranslate nhận chữ bằng Tesseract trên máy, gửi phần chữ đi dịch sang **tiếng Việt**, rồi đặt bản dịch lên bản chụp ở vị trí tương ứng. Kết quả OCR không thay đổi nội dung của cửa sổ gốc.

Trong cửa sổ kết quả: **Space** chuyển bản gốc/bản dịch, cuộn chuột để phóng to hoặc thu nhỏ, kéo để di chuyển ảnh và **Esc** để đóng.

## Kết nối và dữ liệu

- **Nhận chữ OCR không cần mạng** nếu đã có bộ Tesseract và mô hình tương ứng. **Dịch cần mạng** để kết nối dịch vụ.
- Ở chế độ đóng gói qua dịch vụ, ứng dụng gửi văn bản và ngôn ngữ đích. Với OCR, yêu cầu còn có mã từng vùng để ghép kết quả; **không gửi ảnh chụp, tọa độ hay tên tiếng nguồn**.
- Chế độ đóng gói qua dịch vụ không yêu cầu người dùng nhập API key. Nếu tự build với chế độ này, người build cần một địa chỉ dịch HTTPS tương thích mà mình được phép sử dụng. Chế độ cấu hình nhà cung cấp thủ công là một cấu hình build khác. Không đưa khóa vào mã nguồn, bộ cài hoặc nội dung trao đổi công khai.

## Build và đóng gói

1. **Ứng dụng:** [thiết lập Rust và MinGW](native/BUILD.md#desktop-app) trên Debian amd64 với đích `x86_64-pc-windows-gnu`. Hướng dẫn ghi rõ phiên bản, lệnh lấy phụ thuộc theo khóa và cách bật `public-prototype` cho chế độ qua dịch vụ.
2. **Bộ OCR:** [build Tesseract và chuẩn bị mô hình](native/BUILD.md#ocr-engine-and-models). Dùng đúng [7 mô hình và mã kiểm tra](native/build-pins/TESSDATA-FAST-7.tsv).
3. **Bộ cài:** [chuẩn bị gói và đóng bằng NSIS](native/BUILD.md#local-installer-assembly). Xem [thông báo giấy phép thành phần](native/installer/NOTICE.txt).
4. **Kiểm trên Windows:** làm theo [kiểm tra bộ cài](native/BUILD.md#windows-installation-check). Khi chọn ổ hoặc thư mục cha, bộ cài hiển thị thư mục con `NioTranslate`, ví dụ `F:\NioTranslate`. Khi thử một bản mới, dùng hồ sơ Windows sạch hoặc máy ảo; chọn thư mục khác trên cùng hồ sơ không cách ly mục gỡ cài đặt.

### Mã nguồn chính

| Phần | Tệp |
| --- | --- |
| Thanh công cụ và cửa sổ dịch | [`rail.rs`](native/src/rail.rs), [`composer.rs`](native/src/composer.rs) |
| Khay hệ thống và phím tắt | [`tray.rs`](native/src/tray.rs), [`hotkeys.rs`](native/src/hotkeys.rs) |
| Chọn tiếng, chụp và nhận chữ | [`ocr_language_chooser.rs`](native/src/ocr_language_chooser.rs), [`screen_flow.rs`](native/src/screen_flow.rs), [`screen_ocr.rs`](native/src/screen_ocr.rs) |
| Kết quả OCR và dịch qua dịch vụ | [`screen_image_viewer.rs`](native/src/screen_image_viewer.rs), [`translator_public.rs`](native/src/translator_public.rs) |

Bản Windows hiện tại nằm trong [`native/`](native/). Mã Tauri cũ trong [`src/`](src/) và [`ui/`](ui/) được giữ để tham khảo.
