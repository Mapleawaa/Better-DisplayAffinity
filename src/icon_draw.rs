// 程序图标的像素绘制（纯函数、零依赖）。
// 该文件同时被主程序（mod icon_draw）和 build.rs（include!）使用，
// 因此只允许普通注释，不允许模块级文档注释和 use 语句。

pub fn draw_rgba(size: usize) -> Vec<u8> {
    let mut px = vec![0u8; size * size * 4];
    let s = size as f32;
    let radius = s * 0.22;
    let half = s * 0.5;
    let cx = half;
    let cy = s * 0.42;
    let rx = s * 0.33;
    let ry = s * 0.235;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // 圆角矩形底板（带 1px 抗锯齿）
            let qx = (fx - half).abs() - (half - radius);
            let qy = (fy - half).abs() - (half - radius);
            let qxl = qx.max(0.0);
            let qyl = qy.max(0.0);
            let mut d = (qxl * qxl + qyl * qyl).sqrt() + qx.max(qy).min(0.0) - radius;
            d = 0.5 - d;
            let mut a = (d.clamp(0.0, 1.0) * 255.0) as u32;
            let (mut r, mut g, mut b) = (43u32, 52u32, 68u32);

            // 眼睛轮廓（椭圆环，青色）
            let ex = (fx - cx) / rx;
            let ey = (fy - cy) / ry;
            let e = (ex * ex + ey * ey).sqrt();
            let ring = (1.0 - (e - 1.0).abs()).clamp(0.0, 1.0);
            if ring > 0.0 {
                let t = (ring * 255.0) as u32;
                r = mix(r, 79, t);
                g = mix(g, 195, t);
                b = mix(b, 247, t);
                a = a.max(t.min(a));
            }

            // 瞳孔（深色圆）
            let pd = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
            let pupil = (3.5 - pd).clamp(0.0, 1.0);
            if pupil > 0.0 {
                let t = (pupil * 255.0) as u32;
                r = mix(r, 12, t);
                g = mix(g, 18, t);
                b = mix(b, 30, t);
                a = a.max(t.min(a));
            }

            // 斜杠（隐私禁用线，红色，覆盖眼睛）
            let (ax, ay) = (s * 0.22, s * 0.80);
            let (bx, by) = (s * 0.78, s * 0.14);
            let (dx, dy) = (bx - ax, by - ay);
            let len2 = dx * dx + dy * dy;
            let t = (((fx - ax) * dx + (fy - ay) * dy) / len2).clamp(0.0, 1.0);
            let px_ = ax + t * dx;
            let py_ = ay + t * dy;
            let sd = ((fx - px_) * (fx - px_) + (fy - py_) * (fy - py_)).sqrt();
            let line = (1.4 - sd).clamp(0.0, 1.0);
            if line > 0.0 {
                let t2 = (line * 255.0) as u32;
                r = mix(r, 239, t2);
                g = mix(g, 100, t2);
                b = mix(b, 100, t2);
                a = a.max(t2.min(a));
            }

            let i = (y * size + x) * 4;
            px[i] = r as u8;
            px[i + 1] = g as u8;
            px[i + 2] = b as u8;
            px[i + 3] = a as u8;
        }
    }
    px
}

fn mix(base: u32, target: u32, alpha: u32) -> u32 {
    (base * (255 - alpha) + target * alpha) / 255
}
