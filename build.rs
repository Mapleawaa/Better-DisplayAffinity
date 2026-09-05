//! 把运行时绘制的图标打包为 .ico 并嵌入 exe 资源（Explorer/任务栏图标）。

use std::env;
use std::path::PathBuf;

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/icon_draw.rs"));

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon_draw.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // 生成 32x32 图标到 OUT_DIR
    let rgba = draw_rgba(32);
    let ico_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("app.ico");
    if let Err(e) = write_ico(&ico_path, 32, &rgba) {
        panic!("生成图标失败: {e}");
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico_path.to_str().unwrap());
    res.set("FileDescription", "BetterDisplayAffinity 窗口隐私保护");
    res.set("ProductName", "BetterDisplayAffinity");
    if let Err(e) = res.compile() {
        panic!("嵌入资源失败: {e}");
    }
}

/// 将 RGBA 像素编码为单尺寸 32bpp ICO 文件。
fn write_ico(path: &std::path::Path, size: usize, rgba: &[u8]) -> std::io::Result<()> {
    let mut d = Vec::new();
    // ICONDIR
    d.extend(0u16.to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(1u16.to_le_bytes());
    // ICONDIRENTRY
    let img_bytes = (40 + size * size * 4 + size.div_ceil(8) * size) as u32;
    d.push(size as u8);
    d.push(size as u8);
    d.push(0);
    d.push(0);
    d.extend(1u16.to_le_bytes());
    d.extend(32u16.to_le_bytes());
    d.extend(img_bytes.to_le_bytes());
    d.extend(22u32.to_le_bytes());
    // BITMAPINFOHEADER（高度为 XOR+AND 两倍）
    d.extend(40u32.to_le_bytes());
    d.extend((size as i32).to_le_bytes());
    d.extend(((size as i32) * 2).to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(32u16.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend(img_bytes.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    // XOR 数据：BGRA、自底向上
    for y in (0..size).rev() {
        for x in 0..size {
            let i = (y * size + x) * 4;
            d.push(rgba[i + 2]);
            d.push(rgba[i + 1]);
            d.push(rgba[i]);
            d.push(rgba[i + 3]);
        }
    }
    // AND 掩码：全 0（透明度由 alpha 通道决定）
    let row = size.div_ceil(32) * 4;
    d.extend(std::iter::repeat_n(0u8, row * size));
    std::fs::write(path, &d)
}
