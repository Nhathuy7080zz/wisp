#![allow(clippy::match_same_arms)]
//! Complete bilingual string catalog (Vietnamese / English) for `wisp-ui`.

use wisp_core::{ScaleMode, TaskbarAlignment, TaskbarStyle, UiLanguage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Dashboard,
    Wallpapers,
    Taskbar,
    VolumeTweaks,
    PauseRules,
    System,
}

impl Screen {
    pub const ALL: [Self; 6] = [
        Self::Dashboard,
        Self::Wallpapers,
        Self::Taskbar,
        Self::VolumeTweaks,
        Self::PauseRules,
        Self::System,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarContext {
    Desktop,
    Normal,
    Maximized,
    Start,
    Search,
    TaskView,
    BatterySaver,
}

impl TaskbarContext {
    pub const ALL: [Self; 7] = [
        Self::Desktop,
        Self::Normal,
        Self::Maximized,
        Self::Start,
        Self::Search,
        Self::TaskView,
        Self::BatterySaver,
    ];
}

#[must_use]
pub const fn nav_label(lang: UiLanguage, screen: Screen) -> &'static str {
    match (lang, screen) {
        (UiLanguage::Vi, Screen::Dashboard) => "Tổng quan",
        (UiLanguage::Vi, Screen::Wallpapers) => "Hình nền",
        (UiLanguage::Vi, Screen::Taskbar) => "Taskbar Studio",
        (UiLanguage::Vi, Screen::VolumeTweaks) => "Âm lượng & Tweaks",
        (UiLanguage::Vi, Screen::PauseRules) => "Pause & Gaming",
        (UiLanguage::Vi, Screen::System) => "Hệ thống",
        (UiLanguage::En, Screen::Dashboard) => "Dashboard",
        (UiLanguage::En, Screen::Wallpapers) => "Wallpapers",
        (UiLanguage::En, Screen::Taskbar) => "Taskbar Studio",
        (UiLanguage::En, Screen::VolumeTweaks) => "Volume & Tweaks",
        (UiLanguage::En, Screen::PauseRules) => "Pause & Gaming",
        (UiLanguage::En, Screen::System) => "System",
    }
}

#[must_use]
pub const fn screen_subtitle(lang: UiLanguage, screen: Screen) -> &'static str {
    match (lang, screen) {
        (UiLanguage::Vi, Screen::Dashboard) => {
            "Trạng thái hoạt động, bật/tắt nhanh từng module và thông số tài nguyên thực tế."
        }
        (UiLanguage::Vi, Screen::Wallpapers) => {
            "Quản lý video hình nền phần cứng zero-copy (không âm thanh) theo từng màn hình."
        }
        (UiLanguage::Vi, Screen::Taskbar) => {
            "Tùy biến hiệu ứng nền Taskbar theo ngữ cảnh, tương thích hoàn toàn Auto-Hide."
        }
        (UiLanguage::Vi, Screen::VolumeTweaks) => {
            "Lăn chuột chỉnh âm lượng trên Taskbar và các Shell Tweaks an toàn (tắt mặc định)."
        }
        (UiLanguage::Vi, Screen::PauseRules) => {
            "Tự động đưa CPU/GPU về 0% và gỡ mouse hook khi chơi game hoặc che màn hình."
        }
        (UiLanguage::Vi, Screen::System) => {
            "Khởi động cùng Windows, ngôn ngữ, tệp cấu hình và điều khiển tiến trình nền."
        }
        (UiLanguage::En, Screen::Dashboard) => {
            "Live daemon status, quick module switches, and real-time resource telemetry."
        }
        (UiLanguage::En, Screen::Wallpapers) => {
            "Manage zero-copy GPU video-only wallpapers per monitor with cached thumbnails."
        }
        (UiLanguage::En, Screen::Taskbar) => {
            "Event-driven Taskbar backdrop styling per desktop state with full Auto-Hide safety."
        }
        (UiLanguage::En, Screen::VolumeTweaks) => {
            "Taskbar scroll-to-volume control and opt-in safe Shell Tweaks (restored on exit)."
        }
        (UiLanguage::En, Screen::PauseRules) => {
            "Drop CPU/GPU to 0% and unhook mouse input automatically during games or fullscreen."
        }
        (UiLanguage::En, Screen::System) => {
            "Startup behavior, language, config/log shortcuts, and clean daemon lifecycle."
        }
    }
}

#[must_use]
pub fn t(lang: UiLanguage, key: &str) -> &'static str {
    match lang {
        UiLanguage::Vi => match key {
            "daemon_connected" => "Daemon đang chạy",
            "daemon_offline" => "Chế độ ngoại tuyến (file)",
            "status_running" => "Đang hoạt động",
            "status_paused" => "Đang tạm dừng",
            "btn_pause" => "Tạm dừng",
            "btn_resume" => "Tiếp tục",
            "pause_reason_prefix" => "Lý do:",
            "active_desc" => "Hình nền phần cứng zero-copy và các module đang chạy bình thường.",
            "sec_telemetry" => "Tài nguyên tiến trình nền (wisp.exe)",
            "sec_modules" => "Điều khiển nhanh Module",
            "metric_cpu" => "CPU nền",
            "metric_ram" => "RAM (WS)",
            "metric_fps" => "FPS thực tế",
            "metric_autohide" => "Auto-Hide",
            "metric_hook" => "Mouse Hook",
            "state_on" => "Bật",
            "state_off" => "Tắt",
            "state_attached" => "Đang gắn",
            "state_unhooked" => "Đã gỡ",
            "mod_wallpaper" => "Hình nền động GPU",
            "mod_wallpaper_desc" => "Giải mã NV12 phần cứng, 0% âm thanh",
            "mod_taskbar" => "Giao diện Taskbar",
            "mod_taskbar_desc" => "Hiệu ứng theo ngữ cảnh, 0% CPU chờ",
            "mod_volume" => "Lăn chuột âm lượng",
            "mod_volume_desc" => "Cuộn trên Taskbar, tự gỡ khi chơi game",
            "mod_tweaks" => "Shell Tweaks an toàn",
            "mod_tweaks_desc" => "Tùy chọn opt-in, khôi phục sạch khi thoát",

            "wp_monitors" => "Chọn màn hình áp dụng",
            "wp_all_monitors" => "Tất cả màn hình",
            "wp_add_video" => "+ Thêm video",
            "wp_add_folder" => "+ Thêm thư mục",
            "wp_clear_override" => "Dùng chung",
            "wp_scale_mode" => "Chế độ co giãn",
            "wp_fps_limit" => "Giới hạn FPS",
            "wp_fps_native" => "Gốc",
            "wp_drop_hint" => "Kéo-thả video (.mp4, .mkv, .webm) vào cửa sổ",
            "wp_empty_title" => "Chưa có video nào trong thư viện",
            "wp_empty_sub" => {
                "Thêm tệp video hoặc thư mục; ảnh thu nhỏ được tạo 1 lần bằng Media Foundation và lưu đệm ra đĩa."
            }
            "wp_active_badge" => "Đang phát",

            "tb_enable" => "Bật hiệu ứng Taskbar",
            "tb_enable_sub" => "Tự động đổi hiệu ứng theo cửa sổ, 0% CPU chờ.",
            "tb_hide_border" => "Ẩn đường viền trên Taskbar",
            "tb_hide_border_sub" => "Loại bỏ đường kẻ 1px phía trên Taskbar Win11.",
            "tb_context" => "Ngữ cảnh áp dụng",
            "tb_style" => "Kiểu hiệu ứng bề mặt",
            "tb_color_tint" => "Màu phủ & Độ mờ (Opacity)",
            "tb_opacity" => "Độ mờ",
            "tb_preview" => "Xem trước trực quan",
            "tb_shape_section" => "Hình dạng Taskbar (kiểu RoundedTB)",
            "tb_shape" => "Bo góc & tách lề",
            "tb_shape_sub" => "Taskbar nổi, bo tròn; khoảng lề cho click xuyên qua.",
            "tb_shape_dynamic" => "Chế độ Dock (Dynamic)",
            "tb_shape_dynamic_sub" => "Co theo số icon; tách gọn nhất với kiểu Normal/Clear.",
            "tb_shape_tray" => "Hiện khay hệ thống",
            "tb_shape_tray_sub" => "Ở chế độ Dock, giữ khay & đồng hồ thành đảo riêng.",
            "tb_shape_fill" => "Trải rộng khi phóng to",
            "tb_shape_fill_sub" => "Trả về Taskbar đầy đủ khi có cửa sổ maximize.",
            "tb_shape_radius" => "Bán kính bo góc",
            "tb_shape_margin" => "Khoảng lề",
            "tb_autohide_ok" => {
                "Auto-Hide đang BẬT — wisp chỉ áp dụng hiệu ứng khi Taskbar trượt lên, không giữ focus."
            }
            "tb_autohide_std" => {
                "Chế độ Taskbar cố định — áp dụng hiệu ứng trực tiếp trên mọi màn hình."
            }

            "vol_section" => "Lăn chuột chỉnh âm lượng trên Taskbar",
            "vol_enable" => "Bật chỉnh âm lượng bằng con lăn chuột",
            "vol_enable_sub" => "Chỉ phản hồi khi con trỏ nằm trên Taskbar đang hiển thị thực sự.",
            "vol_step" => "Bước nhảy mỗi nấc cuộn",
            "vol_unmute" => "Tự động bỏ tắt tiếng khi cuộn tăng",
            "vol_unmute_sub" => "Bỏ Mute ngay khi người dùng lăn chuột lên trên Taskbar.",
            "vol_unhook" => "Tự gỡ hook chuột khi vào game",
            "vol_unhook_sub" => "Gỡ hook chuột hoàn toàn khi Pause (0 micro-stutter).",
            "tw_section" => "Shell Tweaks an toàn (Opt-in)",
            "tw_enable" => "Kích hoạt nhóm Shell Tweaks",
            "tw_enable_sub" => {
                "Tắt mặc định. Không can thiệp bộ nhớ explorer.exe; luôn khôi phục trạng thái gốc khi thoát wisp."
            }
            "tw_smart_ah" => "Smart Auto-Hide theo cửa sổ Maximized",
            "tw_smart_ah_sub" => {
                "Tác động: Bật Auto-Hide khi có cửa sổ phóng to, tắt khi về Desktop. Khôi phục khi thoát."
            }
            "tw_hide_tb" => "Ẩn gọn thanh Taskbar",
            "tw_hide_tb_sub" => {
                "Tác động: Ẩn cửa sổ Shell_TrayWnd qua ShowWindow. Tự hiện lại sạch sẽ khi tắt hoặc thoát."
            }
            "tw_align" => "Căn lề biểu tượng Taskbar (Windows 11)",
            "tw_align_sub" => {
                "Tác động: Ghi khóa HKCU TaskbarAl (Giữ nguyên / Trái / Giữa). Khôi phục qua restore.toml khi thoát."
            }
            "tw_seconds" => "Hiện giây ở đồng hồ hệ thống",
            "tw_seconds_sub" => {
                "Tác động: Ghi khóa HKCU ShowSecondsInSystemClock (Giữ nguyên / Bật / Tắt). Khôi phục khi thoát."
            }
            "tri_system" => "Hệ thống",
            "align_left" => "Trái",
            "align_center" => "Giữa",

            "pr_enable" => "Bật tự động tạm dừng thông minh",
            "pr_enable_sub" => {
                "Khi Pause, dừng hoàn toàn vòng đọc video (GPU 0%) và gỡ hook chuột."
            }
            "pr_triggers" => "Điều kiện tự động Pause",
            "pr_fullscreen" => "Ứng dụng / Game Fullscreen Exclusive",
            "pr_borderless" => "Game Borderless Fullscreen",
            "pr_maximized" => "Cửa sổ thường phóng to (Maximized)",
            "pr_lock" => "Màn hình khóa (Win+L)",
            "pr_display_off" => "Tắt màn hình / Ngủ",
            "pr_battery" => "Chế độ Tiết kiệm pin (Battery Saver)",
            "pr_tolerance" => "Sai số viền Borderless Fullscreen",
            "pr_always_list" => "Luôn Pause khi ứng dụng sau ở foreground",
            "pr_ignore_list" => "Bỏ qua (không bao giờ Pause)",
            "pr_add_proc" => "+ Thêm tiến trình (.exe)",
            "pr_input_hint" => "Nhập tên .exe rồi nhấn Enter (Esc để hủy)",

            "sys_startup" => "Khởi động cùng Windows",
            "sys_startup_sub" => {
                "Tự chạy wisp.exe âm thầm ở khay hệ thống (chỉ ghi HKCU\\...\\Run, không cần Admin)."
            }
            "sys_language" => "Ngôn ngữ giao diện",
            "sys_language_sub" => {
                "Chuyển đổi trực tiếp giữa Tiếng Việt và English, lưu vào wisp.toml."
            }
            "sys_log_level" => "Mức ghi nhật ký (Log Level)",
            "sys_actions" => "Công cụ & Quản trị Daemon",
            "btn_open_cfg" => "Mở thư mục cấu hình",
            "btn_open_log" => "Mở tệp nhật ký",
            "btn_reset" => "Khôi phục mặc định",
            "btn_restart" => "Khởi động lại Daemon sạch",
            "sys_arch_title" => "Kiến trúc hai tiến trình độc lập",
            "sys_arch_body" => {
                "wisp.exe chạy nền siêu nhẹ không kèm thư viện UI. Đóng cửa sổ wisp-ui.exe này sẽ giải phóng 100% RAM/GPU của giao diện cài đặt ngay lập tức."
            }
            "toast_applied" => "Đã áp dụng trực tiếp qua IPC",
            "toast_saved_file" => "Đã lưu wisp.toml (daemon chưa chạy)",
            "toast_restarted" => "Đang khởi động lại daemon sạch sẽ...",
            "toast_reset" => "Đã khôi phục toàn bộ cài đặt mặc định",
            _ => "",
        },
        UiLanguage::En => match key {
            "daemon_connected" => "Daemon connected",
            "daemon_offline" => "Offline (file mode)",
            "status_running" => "Active",
            "status_paused" => "Paused",
            "btn_pause" => "Pause",
            "btn_resume" => "Resume",
            "pause_reason_prefix" => "Reason:",
            "active_desc" => {
                "Zero-copy GPU wallpaper and active desktop engines are running normally."
            }
            "sec_telemetry" => "Background Daemon Telemetry (wisp.exe)",
            "sec_modules" => "Quick Module Controls",
            "metric_cpu" => "Daemon CPU",
            "metric_ram" => "RAM (WS)",
            "metric_fps" => "Live FPS",
            "metric_autohide" => "Auto-Hide",
            "metric_hook" => "Mouse Hook",
            "state_on" => "On",
            "state_off" => "Off",
            "state_attached" => "Active",
            "state_unhooked" => "Unhooked",
            "mod_wallpaper" => "GPU Live Wallpaper",
            "mod_wallpaper_desc" => "Hardware NV12 decode, zero audio",
            "mod_taskbar" => "Taskbar Styling",
            "mod_taskbar_desc" => "Context-aware backdrop, 0% idle CPU",
            "mod_volume" => "Scroll-to-Volume",
            "mod_volume_desc" => "Taskbar wheel control, unhooks in games",
            "mod_tweaks" => "Safe Shell Tweaks",
            "mod_tweaks_desc" => "Opt-in only, cleanly restored on exit",

            "wp_monitors" => "Target Monitor",
            "wp_all_monitors" => "All Monitors",
            "wp_add_video" => "+ Add Video",
            "wp_add_folder" => "+ Add Folder",
            "wp_clear_override" => "Use Global",
            "wp_scale_mode" => "Scale Mode",
            "wp_fps_limit" => "FPS Limit",
            "wp_fps_native" => "Native",
            "wp_drop_hint" => "Drop videos (.mp4, .mkv, .webm) into this window",
            "wp_empty_title" => "No wallpapers in your library yet",
            "wp_empty_sub" => {
                "Add a video file or folder; thumbnails are extracted once via Media Foundation and cached to disk."
            }
            "wp_active_badge" => "Active",

            "tb_enable" => "Enable Taskbar Appearance Engine",
            "tb_enable_sub" => "Event-driven per-state backdrop styling with zero polling.",
            "tb_hide_border" => "Hide top Taskbar border",
            "tb_hide_border_sub" => "Removes the 1px hairline border above the Windows 11 Taskbar.",
            "tb_context" => "Desktop Context",
            "tb_style" => "Backdrop Style",
            "tb_color_tint" => "Tint Color & Opacity",
            "tb_opacity" => "Opacity",
            "tb_preview" => "Live Visual Preview",
            "tb_shape_section" => "Taskbar Shape (RoundedTB-style)",
            "tb_shape" => "Rounded corners & margins",
            "tb_shape_sub" => "Floating, rounded taskbar; the margin gap is click-through.",
            "tb_shape_dynamic" => "Dock mode (Dynamic)",
            "tb_shape_dynamic_sub" => "Shrinks to fit icons; cleanest with Normal/Clear styles.",
            "tb_shape_tray" => "Show system tray",
            "tb_shape_tray_sub" => "In dock mode, keeps tray & clock as their own island.",
            "tb_shape_fill" => "Fill when maximized",
            "tb_shape_fill_sub" => "Restores the full taskbar while a window is maximized.",
            "tb_shape_radius" => "Corner radius",
            "tb_shape_margin" => "Margin",
            "tb_autohide_ok" => {
                "Windows Auto-Hide is ON — wisp only styles the Taskbar when revealed and never steals focus."
            }
            "tb_autohide_std" => {
                "Standard docked Taskbar — effects apply directly across all displays."
            }

            "vol_section" => "Taskbar Scroll-to-Volume",
            "vol_enable" => "Enable Taskbar scroll volume",
            "vol_enable_sub" => "Only intercepts wheel ticks over a genuinely visible Taskbar.",
            "vol_step" => "Volume step per notch",
            "vol_unmute" => "Unmute on scroll up",
            "vol_unmute_sub" => "Automatically clears mute when scrolling volume upward.",
            "vol_unhook" => "Unhook mouse during games",
            "vol_unhook_sub" => {
                "Calls UnhookWindowsHookEx while paused for guaranteed 0 micro-stutter."
            }
            "tw_section" => "Safe Shell Tweaks (Opt-in)",
            "tw_enable" => "Enable Shell Tweaks module",
            "tw_enable_sub" => {
                "Disabled by default. Never patches explorer.exe memory; restores original state on exit."
            }
            "tw_smart_ah" => "Smart Auto-Hide on Maximized windows",
            "tw_smart_ah_sub" => {
                "Impact: Enables Auto-Hide while a window is maximized, restores on Desktop and exit."
            }
            "tw_hide_tb" => "Hide Taskbar window",
            "tw_hide_tb_sub" => {
                "Impact: Hides Shell_TrayWnd via ShowWindow. Cleanly re-shown when disabled or on exit."
            }
            "tw_align" => "Taskbar Alignment (Windows 11)",
            "tw_align_sub" => {
                "Impact: Sets HKCU TaskbarAl (System / Left / Center). Reverted via restore.toml on exit."
            }
            "tw_seconds" => "Show seconds in system clock",
            "tw_seconds_sub" => {
                "Impact: Sets HKCU ShowSecondsInSystemClock (System / On / Off). Reverted on exit."
            }
            "tri_system" => "System",
            "align_left" => "Left",
            "align_center" => "Center",

            "pr_enable" => "Enable smart auto-pause",
            "pr_enable_sub" => {
                "Halts video decoding (0% GPU) and unhooks mouse input while paused."
            }
            "pr_triggers" => "Pause Conditions",
            "pr_fullscreen" => "Fullscreen Exclusive apps & games",
            "pr_borderless" => "Borderless Fullscreen games",
            "pr_maximized" => "Standard Maximized desktop windows",
            "pr_lock" => "Lock Screen (Win+L)",
            "pr_display_off" => "Display Powered Off / Sleep",
            "pr_battery" => "Windows Battery Saver",
            "pr_tolerance" => "Borderless edge tolerance",
            "pr_always_list" => "Always pause when foreground",
            "pr_ignore_list" => "Ignore processes (never pause)",
            "pr_add_proc" => "+ Add Process (.exe)",
            "pr_input_hint" => "Type process.exe and press Enter (Esc to cancel)",

            "sys_startup" => "Start with Windows",
            "sys_startup_sub" => {
                "Launches wisp.exe silently in the tray (HKCU\\...\\Run only, no Admin needed)."
            }
            "sys_language" => "Interface Language",
            "sys_language_sub" => {
                "Switch immediately between Vietnamese and English, persisted to wisp.toml."
            }
            "sys_log_level" => "Diagnostic Log Level",
            "sys_actions" => "Maintenance & Daemon Controls",
            "btn_open_cfg" => "Open Config Folder",
            "btn_open_log" => "Open Log File",
            "btn_reset" => "Restore Defaults",
            "btn_restart" => "Restart Daemon Cleanly",
            "sys_arch_title" => "Strict Two-Process Architecture",
            "sys_arch_body" => {
                "wisp.exe runs headless with zero GUI framework weight. Closing this wisp-ui.exe window immediately frees 100% of settings UI memory and GPU resources."
            }
            "toast_applied" => "Applied live via Named Pipe IPC",
            "toast_saved_file" => "Saved wisp.toml (daemon offline)",
            "toast_restarted" => "Restarting daemon cleanly...",
            "toast_reset" => "Restored all default settings",
            _ => "",
        },
    }
}

#[must_use]
pub const fn context_label(lang: UiLanguage, ctx: TaskbarContext) -> &'static str {
    match (lang, ctx) {
        (UiLanguage::Vi, TaskbarContext::Desktop) => "Desktop",
        (UiLanguage::Vi, TaskbarContext::Normal) => "Cửa sổ",
        (UiLanguage::Vi, TaskbarContext::Maximized) => "Phóng to",
        (UiLanguage::Vi, TaskbarContext::Start) => "Start",
        (UiLanguage::Vi, TaskbarContext::Search) => "Tìm kiếm",
        (UiLanguage::Vi, TaskbarContext::TaskView) => "Task View",
        (UiLanguage::Vi, TaskbarContext::BatterySaver) => "Tiết kiệm pin",
        (UiLanguage::En, TaskbarContext::Desktop) => "Desktop",
        (UiLanguage::En, TaskbarContext::Normal) => "Normal",
        (UiLanguage::En, TaskbarContext::Maximized) => "Maximized",
        (UiLanguage::En, TaskbarContext::Start) => "Start",
        (UiLanguage::En, TaskbarContext::Search) => "Search",
        (UiLanguage::En, TaskbarContext::TaskView) => "Task View",
        (UiLanguage::En, TaskbarContext::BatterySaver) => "Battery",
    }
}

#[must_use]
pub const fn style_label(style: TaskbarStyle) -> &'static str {
    match style {
        TaskbarStyle::Clear => "Clear",
        TaskbarStyle::Blur => "Blur",
        TaskbarStyle::Acrylic => "Acrylic",
        TaskbarStyle::Opaque => "Opaque",
        TaskbarStyle::Normal => "Normal",
    }
}

#[must_use]
pub const fn scale_label(mode: ScaleMode) -> &'static str {
    match mode {
        ScaleMode::Fill => "Fill",
        ScaleMode::Fit => "Fit",
        ScaleMode::Center => "Center",
        ScaleMode::Stretch => "Stretch",
    }
}

#[must_use]
pub fn alignment_label(lang: UiLanguage, align: Option<TaskbarAlignment>) -> &'static str {
    match align {
        None => t(lang, "tri_system"),
        Some(TaskbarAlignment::Left) => t(lang, "align_left"),
        Some(TaskbarAlignment::Center) => t(lang, "align_center"),
    }
}
