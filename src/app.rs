//! egui 界面：绑定窗口、隐私开关、窗口列表、托盘/热键状态。

use std::collections::HashMap;
use std::sync::mpsc::Receiver;

use egui::{Color32, Context, RichText, ViewportCommand};

use crate::bg::BgEvent;
use crate::win::{self, WindowInfo};

#[derive(Clone, Copy, PartialEq)]
enum StatusKind {
    Info,
    Ok,
    Warn,
    Err,
}

struct BoundWindow {
    hwnd: isize,
    title: String,
    process: String,
}

pub struct App {
    rx: Receiver<BgEvent>,
    bound: Option<BoundWindow>,
    pick_mode: bool,
    hover: Option<WindowInfo>,
    list: Vec<WindowInfo>,
    list_shown: bool,
    /// 被本程序改过 affinity 的窗口 → 各自的原始值（用于退出还原）
    protected_original: HashMap<isize, u32>,
    /// 窗口 → 当前生效的保护模式（MODE_EXCLUDE / MODE_MONITOR）
    protected_mode: HashMap<isize, u32>,
    hotkey_hints: Vec<(&'static str, bool)>,
    status: (String, StatusKind),
    panel_visible: bool,
}

impl App {
    pub fn new(rx: Receiver<BgEvent>) -> Self {
        Self {
            rx,
            bound: None,
            pick_mode: false,
            hover: None,
            list: Vec::new(),
            list_shown: false,
            protected_original: HashMap::new(),
            protected_mode: HashMap::new(),
            hotkey_hints: Vec::new(),
            status: ("就绪。点击「选择窗口」开始。".into(), StatusKind::Info),
            panel_visible: true,
        }
    }

    fn set_status(&mut self, msg: impl Into<String>, kind: StatusKind) {
        self.status = (msg.into(), kind);
    }

    /// 绑定流程：优先用前台窗口（用户先点击目标窗口再按热键），
    /// 前台是本程序时退回光标下的窗口（用户悬停后直接按热键）。
    fn on_pick(&mut self) {
        if !self.pick_mode {
            return;
        }
        let mut candidate: Option<WindowInfo> = None;
        if let Some(fg) = win::foreground_window() {
            if win::pid_of_hwnd(fg) != std::process::id() {
                candidate = Some(WindowInfo {
                    hwnd: win::isize_from_hwnd(fg),
                    title: win::window_title(fg),
                    process: win::process_name_of(fg),
                });
            }
        }
        let candidate = candidate.or_else(|| self.hover.clone());

        match candidate {
            Some(info) if win::pid_of_hwnd(win::hwnd_from_isize(info.hwnd)) != std::process::id() => {
                self.bind(info);
            }
            Some(_) => self.set_status("不能绑定本程序自身的窗口", StatusKind::Warn),
            None => self.set_status("未找到可绑定的窗口，请先将鼠标移到目标窗口上", StatusKind::Warn),
        }
    }

    fn bind(&mut self, info: WindowInfo) {
        let protected = self.protected_original.contains_key(&info.hwnd);
        self.pick_mode = false;
        self.bound = Some(BoundWindow {
            hwnd: info.hwnd,
            title: info.title.clone(),
            process: info.process.clone(),
        });
        self.set_status(
            format!(
                "已绑定「{}」{}",
                truncate(&info.title, 20),
                if protected { "（保护中）" } else { "" }
            ),
            StatusKind::Ok,
        );
    }

    /// 切换某个窗口的保护状态。返回 None 表示窗口已失效。
    fn toggle_window(&mut self, hwnd: isize) {
        if !win::is_window_alive(hwnd) {
            self.protected_original.remove(&hwnd);
            self.protected_mode.remove(&hwnd);
            if self.bound.as_ref().map(|b| b.hwnd) == Some(hwnd) {
                self.bound = None;
            }
            self.set_status("目标窗口已关闭", StatusKind::Warn);
            return;
        }
        let h = win::hwnd_from_isize(hwnd);
        if let std::collections::hash_map::Entry::Vacant(e) = self.protected_original.entry(hwnd) {
            // 未保护 → 开启保护
            let original = win::get_affinity(h);
            match win::enable_protection(h) {
                Ok(mode) => {
                    e.insert(original);
                    self.protected_mode.insert(hwnd, mode);
                    self.set_status(
                        if mode == win::MODE_EXCLUDE {
                            "已开启保护：录屏/截屏软件中将完全不可见"
                        } else {
                            "已开启保护（旧系统黑块模式）"
                        },
                        StatusKind::Ok,
                    );
                }
                Err(msg) => self.set_status(msg, StatusKind::Err),
            }
        } else {
            // 已保护 → 恢复
            match win::disable_protection(h) {
                Ok(()) => {
                    self.protected_original.remove(&hwnd);
                    self.protected_mode.remove(&hwnd);
                    self.set_status("已恢复捕获可见", StatusKind::Ok);
                }
                Err(msg) => self.set_status(msg, StatusKind::Err),
            }
        }
    }

    fn toggle_panel(&mut self, ctx: &Context) {
        self.panel_visible = !self.panel_visible;
        ctx.send_viewport_cmd(ViewportCommand::Visible(self.panel_visible));
        if self.panel_visible {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// 一键退出：还原所有被修改的窗口后结束进程。
    fn exit_restore(&mut self) {
        for hwnd in self.protected_original.keys().copied().collect::<Vec<_>>() {
            if win::is_window_alive(hwnd) {
                let _ = win::disable_protection(win::hwnd_from_isize(hwnd));
            }
        }
        std::process::exit(0);
    }

    fn refresh_list(&mut self) {
        self.list = win::list_windows();
    }

    fn status_color(kind: StatusKind) -> Color32 {
        match kind {
            StatusKind::Info => Color32::from_rgb(150, 158, 170),
            StatusKind::Ok => Color32::from_rgb(140, 220, 140),
            StatusKind::Warn => Color32::from_rgb(240, 200, 90),
            StatusKind::Err => Color32::from_rgb(240, 120, 110),
        }
    }

    /// 预取绑定卡片所需的纯数据，避免在 UI 闭包中同时持有 &self 与 &mut self。
    fn bound_card(&self) -> Option<(isize, String, String, bool, Option<u32>)> {
        self.bound.as_ref().map(|b| {
            (
                b.hwnd,
                truncate(&b.title, 22),
                truncate(&b.process, 30),
                self.protected_original.contains_key(&b.hwnd),
                self.protected_mode.get(&b.hwnd).copied(),
            )
        })
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        // eframe 0.36 的根 Ui 无默认边距，手动加内边距
        egui::Frame::new()
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                self.draw_content(ui);
            });
    }

    fn draw_content(&mut self, ui: &mut egui::Ui) {
        // 标题
        ui.horizontal(|ui| {
                ui.label(RichText::new("窗口隐私保护").heading().strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small("BetterDisplayAffinity");
                });
            });
            ui.separator();

            // ---- 绑定卡片 ----
            if self.pick_mode {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("🎯 拾取模式").strong());
                    ui.label(
                        "把鼠标悬停到目标窗口上（或点击它），然后按 Ctrl+Alt+B 完成绑定。",
                    );
                    ui.add_space(2.0);
                    match &self.hover {
                        Some(h) => {
                            ui.label(format!("光标下：{}", truncate(&h.title, 24)));
                            ui.small(truncate(&h.process, 30));
                        }
                        None => {
                            ui.small("光标下：（请移动到目标窗口上）");
                        }
                    }
                    ui.add_space(2.0);
                    if ui.button("取消拾取").clicked() {
                        self.pick_mode = false;
                    }
                });
        } else if let Some((hwnd, title_s, process_s, protected, mode)) = self.bound_card() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("已绑定：{title_s}")).strong());
                ui.small(process_s);
                    ui.add_space(2.0);
                    let text = if protected {
                        match mode {
                            Some(win::MODE_MONITOR) => "● 保护中（黑块模式）",
                            _ => "● 保护中（录屏完全不可见）",
                        }
                    } else {
                        "○ 未保护"
                    };
                    let color = if protected { Color32::LIGHT_GREEN } else { Color32::GRAY };
                    ui.label(RichText::new(text).color(color));
                    ui.add_space(2.0);
                let btn = egui::Button::new(if protected { "关闭保护（恢复可见）" } else { "更改隐私选项（开启保护）" });
                if ui.add(btn).clicked() {
                    self.toggle_window(hwnd);
                }
                });
            } else {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label("尚未绑定窗口。点击下方「选择窗口」，把鼠标移到目标窗口上，再按 Ctrl+Alt+B。");
                });
            }

            ui.add_space(4.0);

            // ---- 主按钮区 ----
            let wide = ui.available_width();
            let btn_size = egui::vec2(wide * 0.5 - 3.0, 26.0);
            let pick_label = if self.pick_mode { "取消拾取" } else { "选择窗口" };
            ui.horizontal(|ui| {
                if ui
                    .add_sized(btn_size, egui::Button::new(pick_label))
                    .clicked()
                {
                    self.pick_mode = !self.pick_mode;
                }
                if ui.add_sized(btn_size, egui::Button::new("窗口列表")).clicked() {
                    self.list_shown = !self.list_shown;
                    if self.list_shown {
                        self.refresh_list();
                    }
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui
                    .add_sized(btn_size, egui::Button::new("更改隐私选项"))
                    .clicked()
                {
                    if let Some(b) = &self.bound {
                        let hwnd = b.hwnd;
                        self.toggle_window(hwnd);
                    }
                }
                if ui
                    .add_sized(btn_size, egui::Button::new("退出程序").fill(Color32::from_rgb(120, 45, 45)))
                    .clicked()
                {
                    self.exit_restore();
                }
            });

            // ---- 窗口列表 ----
            if self.list_shown {
                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("桌面窗口").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("刷新").clicked() {
                            self.refresh_list();
                        }
                        ui.small(format!("{} 个", self.list.len()));
                    });
                });
                egui::ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
                    if self.list.is_empty() {
                        ui.small("（未找到可用窗口，点「刷新」重试）");
                    }
                    for i in 0..self.list.len() {
                        let (hwnd, title_s, process_s, protected, is_bound) = {
                            let w = &self.list[i];
                            (
                                w.hwnd,
                                truncate(&w.title, 18),
                                truncate(&w.process, 12),
                                self.protected_original.contains_key(&w.hwnd),
                                self.bound.as_ref().map(|b| b.hwnd) == Some(w.hwnd),
                            )
                        };
                        ui.horizontal(|ui| {
                            let label = if protected { "恢复" } else { "隐藏" };
                            if ui
                                .add_sized(egui::vec2(48.0, 18.0), egui::Button::new(label))
                                .clicked()
                            {
                                self.toggle_window(hwnd);
                            }
                            if is_bound {
                                ui.label(RichText::new("▶").color(Color32::LIGHT_GREEN).small());
                            } else {
                                ui.label(RichText::new(" ").small());
                            }
                            let title_text = if is_bound {
                                RichText::new(title_s).strong()
                            } else {
                                RichText::new(title_s)
                            };
                            ui.label(title_text);
                            ui.small(RichText::new(process_s).color(Color32::GRAY));
                        });
                    }
                });
            }

            // ---- 底部：热键提示 + 状态 ----
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.hotkey_hints.is_empty() {
                        ui.small("热键注册中…");
                    }
                    for (name, ok) in &self.hotkey_hints {
                        let text = if *ok {
                            format!("[{name}]")
                        } else {
                            format!("[{name} 被占用]")
                        };
                        ui.label(
                            RichText::new(text)
                                .small()
                                .color(if *ok { Color32::GRAY } else { Color32::from_rgb(240, 120, 110) }),
                        );
                    }
                });
                ui.add_space(3.0);
                let (msg, kind) = (&self.status.0, self.status.1);
                ui.label(RichText::new(msg).color(Self::status_color(kind)));
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // 后台事件
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::HotkeysReady(v) => self.hotkey_hints = v,
                BgEvent::Pick => self.on_pick(),
                BgEvent::Toggle => {
                    if let Some(b) = &self.bound {
                        let hwnd = b.hwnd;
                        self.toggle_window(hwnd);
                    } else {
                        self.set_status("尚未绑定窗口，请先点击「选择窗口」", StatusKind::Warn);
                    }
                }
                BgEvent::TogglePanel => self.toggle_panel(&ctx),
                BgEvent::Quit => self.exit_restore(),
            }
        }

        // 关闭按钮 = 隐藏到托盘，不退出
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.panel_visible = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        // 拾取模式：轮询光标下的窗口
        if self.pick_mode {
            self.hover = win::hwnd_under_cursor()
                .filter(|h| win::pid_of_hwnd(*h) != std::process::id())
                .map(|h| WindowInfo {
                    hwnd: win::isize_from_hwnd(h),
                    title: win::window_title(h),
                    process: win::process_name_of(h),
                });
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.pick_mode = false;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }

        self.draw(ui);
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    }
}
