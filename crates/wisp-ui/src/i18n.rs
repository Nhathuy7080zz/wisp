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
pub fn t(lang: UiLanguage, key: &str) -> &'static str {
    match lang {
        UiLanguage::Vi => match key {
            "daemon_connected" => "Đã kết nối wisp",
            "daemon_offline" => "wisp chưa chạy",
            "status_running" => "Đang chạy",
            "status_paused" => "Đang tạm dừng",
            "btn_pause" => "Tạm dừng",
            "btn_resume" => "Tiếp tục",
            "pause_reason_prefix" => "Lý do:",
            "uptime" => "Đã chạy",
            "active_desc" => "Mọi module đang hoạt động.",
            "sec_telemetry" => "Tài nguyên",
            "sec_modules" => "Module",
            "metric_cpu" => "CPU",
            "metric_ram" => "RAM",
            "metric_fps" => "FPS",
            "metric_autohide" => "Auto-Hide",
            "metric_hook" => "Hook chuột",
            "state_on" => "Bật",
            "state_off" => "Tắt",
            "state_attached" => "Đã gắn",
            "state_unhooked" => "Đã gỡ",
            "mod_wallpaper" => "Hình nền động",
            "mod_taskbar" => "Hiệu ứng Taskbar",
            "mod_volume" => "Lăn chuột chỉnh âm lượng",
            "mod_tweaks" => "Shell Tweaks",

            "wp_monitors" => "Màn hình",
            "wp_library" => "Thư viện",
            "wp_all_monitors" => "Tất cả màn hình",
            "wp_add_video" => "+ Thêm video",
            "wp_add_folder" => "+ Thêm thư mục",
            "wp_clear_override" => "Dùng chung",
            "wp_scale_mode" => "Co giãn",
            "wp_fps_limit" => "Giới hạn FPS",
            "wp_fps_native" => "Gốc",
            "wp_drop_hint" => "Kéo thả video vào cửa sổ",
            "wp_empty_title" => "Thư viện trống",
            "wp_empty_sub" => "Thêm video hoặc kéo thả vào đây.",
            "wp_active_badge" => "Đang phát",

            "tb_enable" => "Hiệu ứng Taskbar",
            "tb_hide_border" => "Ẩn viền trên",
            "tb_context" => "Ngữ cảnh",
            "tb_style" => "Hiệu ứng",
            "tb_color_tint" => "Màu phủ",
            "tb_opacity" => "Độ mờ",
            "tb_preview" => "Xem trước",
            "tb_shape_section" => "Hình dạng Taskbar",
            "tb_shape" => "Bo góc & tách lề",
            "tb_shape_dynamic" => "Chế độ Dock",
            "tb_shape_tray" => "Giữ khay hệ thống",
            "tb_shape_fill" => "Trải rộng khi phóng to",
            "tb_shape_radius" => "Bo góc",
            "tb_shape_margin" => "Khoảng lề",
            "tb_autohide_ok" => "Auto-Hide đang bật: hiệu ứng áp dụng khi Taskbar hiện ra.",
            "tb_autohide_std" => "Taskbar luôn hiện.",

            "vol_section" => "Âm lượng",
            "vol_enable" => "Lăn chuột trên Taskbar để chỉnh âm lượng",
            "vol_step" => "Mỗi nấc cuộn",
            "vol_unmute" => "Bỏ tắt tiếng khi cuộn lên",
            "vol_unhook" => "Gỡ hook chuột khi chơi game",
            "tw_section" => "Shell Tweaks",
            "tw_enable" => "Bật Shell Tweaks",
            "tw_enable_sub" => "Mọi thay đổi được hoàn tác khi thoát wisp.",
            "tw_smart_ah" => "Tự ẩn Taskbar khi có cửa sổ phóng to",
            "tw_hide_tb" => "Ẩn hẳn Taskbar",
            "tw_align" => "Căn icon Taskbar",
            "tw_seconds" => "Hiện giây trên đồng hồ",
            "tri_system" => "Mặc định",
            "align_left" => "Trái",
            "align_center" => "Giữa",

            "pr_enable" => "Tự động tạm dừng",
            "pr_triggers" => "Tạm dừng khi",
            "pr_fullscreen" => "Game/app toàn màn hình",
            "pr_borderless" => "Game borderless",
            "pr_maximized" => "Cửa sổ phủ kín màn hình",
            "pr_lock" => "Khóa máy",
            "pr_display_off" => "Màn hình tắt",
            "pr_battery" => "Bật tiết kiệm pin",
            "pr_tolerance" => "Dung sai viền borderless",
            "pr_always_list" => "Luôn tạm dừng vì các app này",
            "pr_ignore_list" => "Không bao giờ tạm dừng vì",
            "pr_add_proc" => "+ Thêm .exe",
            "pr_input_hint" => "Nhập tên .exe, Enter để thêm, Esc để hủy",

            "sys_startup" => "Khởi động cùng Windows",
            "sys_language" => "Ngôn ngữ",
            "lang_auto" => "Tự động",
            "sys_logging" => "Ghi log ra file",
            "sys_logging_sub" => "Có hiệu lực từ lần chạy wisp sau.",
            "sys_actions" => "Công cụ",
            "sys_config_path" => "Cấu hình",
            "btn_open_cfg" => "Mở thư mục cấu hình",
            "btn_open_log" => "Mở file log",
            "btn_reset" => "Khôi phục mặc định",
            "btn_restart" => "Khởi động lại wisp",
            "toast_applied" => "Đã áp dụng",
            "toast_saved_file" => "Đã lưu (wisp chưa chạy)",
            "toast_restarted" => "Đang khởi động lại wisp…",
            "toast_reset" => "Đã khôi phục mặc định",
            _ => "",
        },
        UiLanguage::En => match key {
            "daemon_connected" => "Connected to wisp",
            "daemon_offline" => "wisp isn't running",
            "status_running" => "Running",
            "status_paused" => "Paused",
            "btn_pause" => "Pause",
            "btn_resume" => "Resume",
            "pause_reason_prefix" => "Reason:",
            "uptime" => "Up",
            "active_desc" => "All modules are running.",
            "sec_telemetry" => "Resources",
            "sec_modules" => "Modules",
            "metric_cpu" => "CPU",
            "metric_ram" => "RAM",
            "metric_fps" => "FPS",
            "metric_autohide" => "Auto-hide",
            "metric_hook" => "Mouse hook",
            "state_on" => "On",
            "state_off" => "Off",
            "state_attached" => "Attached",
            "state_unhooked" => "Removed",
            "mod_wallpaper" => "Live wallpaper",
            "mod_taskbar" => "Taskbar effects",
            "mod_volume" => "Scroll to change volume",
            "mod_tweaks" => "Shell tweaks",

            "wp_monitors" => "Monitor",
            "wp_library" => "Library",
            "wp_all_monitors" => "All monitors",
            "wp_add_video" => "+ Add video",
            "wp_add_folder" => "+ Add folder",
            "wp_clear_override" => "Use global",
            "wp_scale_mode" => "Scaling",
            "wp_fps_limit" => "FPS limit",
            "wp_fps_native" => "Native",
            "wp_drop_hint" => "Drop videos onto this window",
            "wp_empty_title" => "Your library is empty",
            "wp_empty_sub" => "Add a video or drop one here.",
            "wp_active_badge" => "Playing",

            "tb_enable" => "Taskbar effects",
            "tb_hide_border" => "Hide top border",
            "tb_context" => "Context",
            "tb_style" => "Effect",
            "tb_color_tint" => "Tint",
            "tb_opacity" => "Opacity",
            "tb_preview" => "Preview",
            "tb_shape_section" => "Taskbar shape",
            "tb_shape" => "Rounded & floating",
            "tb_shape_dynamic" => "Dock mode",
            "tb_shape_tray" => "Keep system tray",
            "tb_shape_fill" => "Full width when maximized",
            "tb_shape_radius" => "Corner radius",
            "tb_shape_margin" => "Margin",
            "tb_autohide_ok" => "Auto-hide is on: effects apply when the taskbar slides in.",
            "tb_autohide_std" => "Taskbar always visible.",

            "vol_section" => "Volume",
            "vol_enable" => "Scroll on the taskbar to change volume",
            "vol_step" => "Step per notch",
            "vol_unmute" => "Unmute when scrolling up",
            "vol_unhook" => "Remove mouse hook in games",
            "tw_section" => "Shell tweaks",
            "tw_enable" => "Enable shell tweaks",
            "tw_enable_sub" => "Everything is undone when wisp exits.",
            "tw_smart_ah" => "Auto-hide taskbar when a window is maximized",
            "tw_hide_tb" => "Hide the taskbar",
            "tw_align" => "Taskbar alignment",
            "tw_seconds" => "Show seconds on the clock",
            "tri_system" => "Default",
            "align_left" => "Left",
            "align_center" => "Center",

            "pr_enable" => "Auto-pause",
            "pr_triggers" => "Pause when",
            "pr_fullscreen" => "Fullscreen game or app",
            "pr_borderless" => "Borderless game",
            "pr_maximized" => "Windows fill the screen",
            "pr_lock" => "PC is locked",
            "pr_display_off" => "Display is off",
            "pr_battery" => "Battery saver is on",
            "pr_tolerance" => "Borderless edge tolerance",
            "pr_always_list" => "Always pause for these apps",
            "pr_ignore_list" => "Never pause for these apps",
            "pr_add_proc" => "+ Add .exe",
            "pr_input_hint" => "Type a .exe name, Enter to add, Esc to cancel",

            "sys_startup" => "Start with Windows",
            "sys_language" => "Language",
            "lang_auto" => "Auto",
            "sys_logging" => "Write a log file",
            "sys_logging_sub" => "Takes effect next time wisp starts.",
            "sys_actions" => "Tools",
            "sys_config_path" => "Config",
            "btn_open_cfg" => "Open config folder",
            "btn_open_log" => "Open log file",
            "btn_reset" => "Restore defaults",
            "btn_restart" => "Restart wisp",
            "toast_applied" => "Applied",
            "toast_saved_file" => "Saved (wisp isn't running)",
            "toast_restarted" => "Restarting wisp…",
            "toast_reset" => "Defaults restored",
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
pub const fn style_label(lang: UiLanguage, style: TaskbarStyle) -> &'static str {
    match (lang, style) {
        (UiLanguage::Vi, TaskbarStyle::Clear) => "Trong suốt",
        (UiLanguage::Vi, TaskbarStyle::Blur) => "Làm mờ",
        (UiLanguage::Vi, TaskbarStyle::Opaque) => "Màu đặc",
        (UiLanguage::Vi, TaskbarStyle::Normal) => "Mặc định",
        (_, TaskbarStyle::Acrylic) => "Acrylic",
        (UiLanguage::En, TaskbarStyle::Clear) => "Clear",
        (UiLanguage::En, TaskbarStyle::Blur) => "Blur",
        (UiLanguage::En, TaskbarStyle::Opaque) => "Opaque",
        (UiLanguage::En, TaskbarStyle::Normal) => "Default",
    }
}

#[must_use]
pub const fn scale_label(lang: UiLanguage, mode: ScaleMode) -> &'static str {
    match (lang, mode) {
        (UiLanguage::Vi, ScaleMode::Fill) => "Lấp đầy",
        (UiLanguage::Vi, ScaleMode::Fit) => "Vừa khít",
        (UiLanguage::Vi, ScaleMode::Center) => "Căn giữa",
        (UiLanguage::Vi, ScaleMode::Stretch) => "Kéo giãn",
        (UiLanguage::En, ScaleMode::Fill) => "Fill",
        (UiLanguage::En, ScaleMode::Fit) => "Fit",
        (UiLanguage::En, ScaleMode::Center) => "Center",
        (UiLanguage::En, ScaleMode::Stretch) => "Stretch",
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
