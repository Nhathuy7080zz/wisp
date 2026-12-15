# wisp

[English](README.md)

wisp là một ứng dụng nhỏ chạy dưới khay hệ thống của Windows 11. Nó phát video làm hình nền, đổi giao diện taskbar và cho bạn chỉnh âm lượng bằng cách lăn chuột trên taskbar. wisp được viết bằng Rust trên nền Win32 API, nên không có trình duyệt nào chạy ngầm.

## Tính năng

- Hình nền video, giải mã bằng GPU và vẽ phía sau các icon desktop, giữ nguyên độ phân giải và tốc độ khung hình của file. wisp không bao giờ mở track âm thanh, nên hình nền không thể phát ra tiếng.
- Tự động tạm dừng. Khi bạn mở game toàn màn hình hoặc borderless, khóa máy, hoặc khi màn hình tắt, hình nền ngừng giải mã và CPU, GPU về 0% cho tới khi bạn quay lại. Bạn cũng có thể cho wisp tạm dừng mỗi khi cửa sổ phủ kín màn hình (một cửa sổ phóng to, hoặc nhiều cửa sổ snap cạnh nhau), hoặc khi chạy một số app nhất định.
- Mỗi tình huống một kiểu taskbar: Trong suốt, Làm mờ, Acrylic, Màu đặc hoặc Mặc định của Windows, chỉnh riêng cho desktop, cửa sổ thường, cửa sổ phóng to, Start, Search, Task View và chế độ tiết kiệm pin. Taskbar tự ẩn vẫn hoạt động bình thường.
- Taskbar bo góc, nổi tách khỏi mép màn hình, có chế độ dock thu gọn taskbar vừa đủ các icon, và trải lại hết chiều ngang khi có cửa sổ phóng to.
- Lăn chuột trên taskbar để chỉnh âm lượng. Hook chuột được gỡ ra trong lúc bạn chơi game, nên không thể gây trễ thao tác.
- Một số tinh chỉnh shell tùy chọn, mặc định đều tắt: chỉ tự ẩn taskbar khi có cửa sổ phóng to, ẩn hẳn taskbar, dời icon sang trái, hoặc hiện giây trên đồng hồ. wisp ghi lại những gì nó đã đổi và trả mọi thứ về như cũ khi thoát.
- Tiếng Anh và tiếng Việt. wisp dùng theo ngôn ngữ hiển thị của Windows, và bạn có thể tự chọn trong Cài đặt.

## Cài đặt

Tải file `wisp-<phiên bản>-setup.exe` mới nhất ở trang [Releases](https://github.com/Nhathuy7080zz/wisp/releases) rồi chạy. Bộ cài chỉ cài cho tài khoản của bạn, vào `%LOCALAPPDATA%\Programs\wisp`, nên không bao giờ hỏi quyền quản trị. wisp cần Windows 10 1903 trở lên và được phát triển, thử nghiệm trên Windows 11. Bộ cài chưa được ký số, nên SmartScreen có thể cảnh báo: chọn More info, rồi Run anyway.

Muốn wisp tự chạy khi đăng nhập, bật **Khởi động cùng Windows** trong Cài đặt.

Để gỡ wisp, vào Settings > Apps và chọn Uninstall. Trình gỡ cài đặt sẽ tắt wisp, trả taskbar về như cũ, rồi xóa chương trình, cài đặt của bạn (`%APPDATA%\wisp`), log và bộ nhớ đệm (`%LOCALAPPDATA%\wisp`) cùng các mục registry wisp đã tạo. Explorer giữ một file nhỏ của wisp cho tới khi khởi động lại, nên trình gỡ sẽ hỏi có khởi động lại Explorer không; nếu bạn chọn không, file đó được xóa ở lần đăng nhập sau.

### Build từ mã nguồn

Bạn cần bộ công cụ Rust MSVC.

```powershell
git clone https://github.com/Nhathuy7080zz/wisp.git
cd wisp
cargo build --release --workspace
.\target\release\wisp.exe
```

Để `wisp.exe`, `wisp-ui.exe` và `wisp_tap.dll` chung một thư mục. Muốn build cả bộ cài, cài [Inno Setup 7](https://jrsoftware.org/isinfo.php) rồi chạy lệnh dưới đây; bộ cài được ghi vào `target\installer\`.

```powershell
& "C:\Program Files\Inno Setup 7\ISCC.exe" installer\wisp.iss
```

## Sử dụng

wisp nằm ở khu vực thông báo (khay hệ thống).

| Trên icon ở khay | Kết quả |
|---|---|
| Click | Tạm dừng hoặc tiếp tục |
| Click đúp | Mở Cài đặt, hoặc đưa cửa sổ lên trước nếu nó đang mở |
| Chuột phải | Menu: tạm dừng, Cài đặt, tải lại cấu hình, thoát |

Rê chuột lên icon để xem wisp đang chạy hay đang tạm dừng, và vì sao. Icon chuyển sang màu xám khi wisp tạm dừng.

Cài đặt là một chương trình riêng, `wisp-ui.exe`. Nó chỉ chạy khi cửa sổ đang mở, và đóng cửa sổ là trả lại toàn bộ bộ nhớ nó đã dùng. Thêm video ở trang **Hình nền** hoặc kéo thả file vào cửa sổ. File MP4, MKV, WebM và MOV đều dùng được nếu Windows phát được chúng; HEVC, VP9 và AV1 cần cài extension codec tương ứng từ Microsoft Store.

## Cấu hình

Cài đặt lưu mọi thứ vào `wisp.toml`, và wisp áp dụng thay đổi ngay khi file được lưu. Bạn cũng có thể sửa file bằng tay: [`wisp.example.toml`](wisp.example.toml) liệt kê mọi tùy chọn kèm chú thích. wisp tìm `wisp.toml` cạnh `wisp.exe` trước, sau đó ở `%APPDATA%\wisp\wisp.toml`. Dùng `--config <path>` để chỉ tới chỗ khác.

```toml
[general]
language = "auto"   # auto (theo Windows) | vi | en

[logging]
enabled = false     # ghi ra %LOCALAPPDATA%\wisp\wisp.log
level = "info"
```

## Log và xử lý sự cố

Mặc định log bị tắt. wisp không ghi file log nào và không tốn gì cho việc ghi log. Khi cần log, đặt `enabled = true` trong mục `[logging]`, hoặc chạy wisp kèm một cờ:

```powershell
.\wisp.exe --log      # ghi log ở mức đặt trong wisp.toml
.\wisp.exe --debug    # ghi mọi thứ, ở mức debug
```

Log được ghi vào `%LOCALAPPDATA%\wisp\wisp.log` và bắt đầu lại từ đầu khi đạt 2 MB. Vài tùy chọn khác có ích khi có sự cố:

| Tùy chọn | Tác dụng |
|---|---|
| `--check-config` | Kiểm tra lỗi trong `wisp.toml` rồi thoát |
| `--restore` | Hoàn tác các tinh chỉnh shell còn sót lại, chẳng hạn sau khi wisp bị crash, rồi thoát |
| `--smoke-test` | Khởi động mọi thành phần của wisp một lần rồi thoát |
| `--soak-test` | Tạm dừng và tiếp tục 25 lần, kiểm tra không rò rỉ handle |

## Mức dùng tài nguyên

Đo trên Windows 11 build 26300 với iGPU Intel Arc, khi desktop đang hiển thị:

| Tình huống | wisp.exe |
|---|---|
| Tạm dừng (game, màn hình khóa, màn hình tắt) | 0% CPU, không engine GPU nào quá 0,05%, hook chuột đã gỡ |
| Hình nền 1080p60 HEVC | 0,2% CPU, khoảng 12% bộ giải mã video, 5,5% 3D |
| Hình nền 4K48 H.264 | khoảng 38% bộ giải mã video, 6,5% 3D |

Sau 25 vòng tạm dừng và tiếp tục, số handle kernel, GDI và USER vẫn bằng lúc đầu.

## Giới hạn đã biết

- Chi phí giải mã phụ thuộc vào video. File 4K tốn khoảng gấp ba file 1080p, và một clip rất ngắn chỉ có một keyframe sẽ khiến tải của bộ giải mã tăng rồi giảm mỗi vòng lặp. wisp không hạ độ phân giải hay tốc độ khung hình để che chuyện này, nên nếu muốn nhẹ nhất, hãy dùng file 1080p hoặc 30 fps.
- Ở chế độ dock với kiểu Làm mờ, Acrylic, Màu đặc hoặc Trong suốt có màu, Windows vẽ lớp nền lên toàn bộ vùng taskbar, nên khoảng trống giữa các icon và khay vẫn bị phủ màu. Kiểu Mặc định và kiểu Trong suốt không màu thì khoảng trống đó sạch.
- Sau khi cập nhật wisp, taskbar có thể vẫn giữ nền gốc cho tới khi Explorer khởi động lại, ví dụ ở lần đăng nhập sau. Explorer vẫn giữ `wisp_tap.dll` của bản trước, và nạp thêm một bản nữa vào cùng Explorer có thể làm nó crash, nên wisp chờ.

## Cách hoạt động

- Hình nền: Media Foundation giải mã từng khung hình vào bộ nhớ của card đồ họa đang điều khiển màn hình. Một lượt shader chuyển đổi khung hình cho swap chain kiểu flip, hiển thị qua DirectComposition, và một timer độ phân giải cao canh nhịp khung hình theo timestamp của chúng.
- Taskbar: wisp phản ứng theo sự kiện cửa sổ, nên không tốn CPU khi không có gì thay đổi, và đặt lớp nền bằng `SetWindowCompositionAttribute`. Trên Windows 11, một DLL nhỏ (`wisp_tap.dll`) dùng XAML Diagnostics API của Microsoft để xóa nền gốc của taskbar, và khôi phục nó khi wisp thoát hoặc bị crash.
- Âm lượng: một hook chuột cấp thấp chỉ so vị trí con trỏ với vị trí taskbar và chuyển thay đổi sang một luồng Core Audio.

Mã nguồn được chia thành các crate trong [`crates/`](crates/).

## Lời cảm ơn

wisp là một dự án Rust độc lập, xây dựng dựa trên ý tưởng từ bốn dự án dưới đây, và công lao cho những ý tưởng đó thuộc về tác giả của chúng. Nếu cần phiên bản đầy đủ, trưởng thành của một tính năng, hãy dùng dự án gốc.

- [Lively Wallpaper](https://github.com/lively-community/lively): hình nền video phía sau icon desktop, tự tạm dừng khi có game hoặc app toàn màn hình ở phía trước.
- [TranslucentTB](https://github.com/translucenttb/translucenttb): mỗi trạng thái desktop một kiểu taskbar, và dùng XAML Diagnostics để đổi giao diện taskbar Windows 11.
- [Windhawk](https://github.com/ramensoftware/windhawk): các mod taskbar, trong đó có lăn chuột để chỉnh âm lượng, và nguyên tắc mọi tinh chỉnh đều do người dùng chủ động bật và đều hoàn tác được.
- [RoundedTB](https://github.com/RoundedTB/RoundedTB): bo góc và khoảng cách lề, chế độ dock, khay tách riêng, và taskbar trải hết chiều ngang khi có cửa sổ phóng to.

## Giấy phép

AGPL-3.0. Xem [LICENSE](LICENSE).
