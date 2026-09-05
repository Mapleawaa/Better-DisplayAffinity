#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! BetterDisplayAffinity —— 通过 SetWindowDisplayAffinity 为任意窗口提供
//! 录屏/截屏隐私保护的小工具。

mod app;
mod bg;
mod icon_draw;
mod win;

use std::sync::Arc;

fn main() {
    // 单实例
    if !win::single_instance() {
        return;
    }

    let rgba = icon_draw::draw_rgba(32);
    let icon = egui::IconData {
        width: 32,
        height: 32,
        rgba,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([340.0, 470.0])
            .with_min_inner_size([320.0, 400.0])
            .with_always_on_top()
            .with_icon(icon),
        ..Default::default()
    };

    let result = eframe::run_native(
        "BetterDisplayAffinity",
        options,
        Box::new(|cc| {
            load_chinese_fonts(&cc.egui_ctx);
            let (tx, rx) = std::sync::mpsc::channel();
            bg::spawn(cc.egui_ctx.clone(), tx);
            Ok(Box::new(app::App::new(rx)))
        }),
    );
    if let Err(e) = result {
        eprintln!("BetterDisplayAffinity 启动失败: {e}");
    }
}

/// egui 默认字体不含 CJK 字形，运行时加载系统微软雅黑作为回退字体。
fn load_chinese_fonts(ctx: &egui::Context) {
    let candidates = [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/msyh.ttf",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/simsun.ttc",
    ];
    for path in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let mut fonts = egui::FontDefinitions::default();
        let data = egui::FontData::from_owned(bytes);
        fonts.font_data.insert("zh".to_owned(), Arc::new(data));
        if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            f.push("zh".to_owned());
        }
        if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            f.push("zh".to_owned());
        }
        ctx.set_fonts(fonts);
        return;
    }
    eprintln!("未找到系统中文字体，界面中文可能显示为方块");
}
