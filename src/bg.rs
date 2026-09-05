//! 后台线程：注册全局热键 + 托盘图标/菜单。
//!
//! `RegisterHotKey` 与托盘窗口消息都需要一个专用的 Win32 消息泵，
//! 放在独立线程里与 egui 事件循环解耦；事件经 mpsc 通道发给 UI，
//! 同时通过 `ctx.request_repaint()` 唤醒界面刷新。

use std::sync::mpsc::Sender;

use egui::Context;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, MSG, WM_HOTKEY,
};

/// 后台线程 → UI 的事件。
#[derive(Debug)]
pub enum BgEvent {
    /// 热键注册结果（名称, 是否成功）
    HotkeysReady(Vec<(&'static str, bool)>),
    /// Ctrl+Alt+B：绑定光标下/前台窗口
    Pick,
    /// Ctrl+Alt+D：切换绑定窗口的隐私保护
    Toggle,
    /// Ctrl+Alt+H 或托盘：显示/隐藏面板
    TogglePanel,
    /// 托盘菜单「退出」
    Quit,
}

pub fn spawn(ctx: Context, tx: Sender<BgEvent>) {
    let _ = std::thread::Builder::new()
        .name("bg-hotkey-tray".into())
        .spawn(move || unsafe { bg_main(ctx, tx) });
}

unsafe fn bg_main(ctx: Context, tx: Sender<BgEvent>) {
    // ---- 全局热键 ----
    let hotkeys: [(&'static str, i32, u32); 3] = [
        ("Ctrl+Alt+B 绑定窗口", 1, b'B' as u32),
        ("Ctrl+Alt+D 切换隐私", 2, b'D' as u32),
        ("Ctrl+Alt+H 面板显隐", 3, b'H' as u32),
    ];
    let mut status = Vec::with_capacity(hotkeys.len());
    for (name, id, vk) in hotkeys {
        let ok = RegisterHotKey(None, id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, vk).is_ok();
        status.push((name, ok));
    }
    let _ = tx.send(BgEvent::HotkeysReady(status));
    ctx.request_repaint();

    // ---- 托盘 ----
    if let Err(e) = build_tray() {
        eprintln!("托盘初始化失败: {e}");
    }

    // ---- 消息泵 ----
    let mut msg = MSG::default();
    loop {
        if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
            break;
        }
        if msg.message == WM_HOTKEY {
            let ev = match msg.wParam.0 {
                1 => BgEvent::Pick,
                2 => BgEvent::Toggle,
                _ => BgEvent::TogglePanel,
            };
            let _ = tx.send(ev);
            ctx.request_repaint();
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);

        // 托盘菜单/点击事件在 DispatchMessage 里派发到内部通道，这里取走
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let ev = if ev.id().as_ref() == "quit" {
                BgEvent::Quit
            } else {
                BgEvent::TogglePanel
            };
            let _ = tx.send(ev);
            ctx.request_repaint();
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if matches!(ev, TrayIconEvent::Click { .. }) {
                let _ = tx.send(BgEvent::TogglePanel);
                ctx.request_repaint();
            }
        }
    }
}

fn build_tray() -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let icon = Icon::from_rgba(crate::icon_draw::draw_rgba(32), 32, 32)?;
    let menu = Menu::new();
    let show = MenuItem::with_id("toggle", "显示 / 隐藏面板", true, None);
    let quit = MenuItem::with_id("quit", "退出并还原全部窗口", true, None);
    menu.append_items(&[&show, &quit])?;
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_tooltip("BetterDisplayAffinity — 窗口隐私保护")
        .build()?;
    Ok(tray)
}
