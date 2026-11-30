// Build script: draws the app icon, embeds it as .ico, and emits RGBA for the window icon.
use std::{env, fs, path::PathBuf};

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Signed distance to a rounded rect (negative inside)
fn sd_round_rect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - hw + r;
    let qy = (py - cy).abs() - hh + r;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn blend(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
    let a = a.clamp(0.0, 1.0);
    for i in 0..3 {
        dst[i] = dst[i] * (1.0 - a) + src[i] * a;
    }
    dst[3] = dst[3] + a * (1.0 - dst[3]);
}

/// Color at a point in unit space (0..1)
fn shade(u: f32, v: f32, aa: f32) -> [f32; 4] {
    // Minimal style: solid blue rounded square + white folded page + bold "T".
    // Matches UI accent (37, 99, 235); no gradients so it reads at 16px.
    const ACCENT: [f32; 3] = [37.0 / 255.0, 99.0 / 255.0, 235.0 / 255.0];
    const FOLD: [f32; 3] = [0.75, 0.82, 0.98];
    let fill = |d: f32| 1.0 - smoothstep(-aa, aa, d);
    let mut c = [0.0f32, 0.0, 0.0, 0.0];

    // Background
    blend(&mut c, ACCENT, fill(sd_round_rect(u, v, 0.5, 0.5, 0.44, 0.44, 0.22)));

    // Page: x 0.30..0.70, y 0.20..0.80; top-right cut along u - v = 0.38 for a 0.12 fold
    let in_doc = fill(sd_round_rect(u, v, 0.5, 0.5, 0.20, 0.30, 0.035));
    let keep = 1.0 - smoothstep(-aa, aa, (u - v - 0.38) / 2f32.sqrt());
    blend(&mut c, [1.0, 1.0, 1.0], in_doc * keep);
    // Fold triangle: u > 0.58, v < 0.32, u - v <= 0.38
    let tri = fill(v - 0.32) * fill(0.58 - u) * keep;
    blend(&mut c, FOLD, tri);

    // Bold "T"
    let bar = fill(sd_round_rect(u, v, 0.5, 0.43, 0.115, 0.038, 0.012));
    let stem = fill(sd_round_rect(u, v, 0.5, 0.555, 0.04, 0.155, 0.012));
    blend(&mut c, ACCENT, bar.max(stem) * in_doc);
    c
}

fn render(size: u32) -> Vec<u8> {
    let ss = 4u32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let aa = 1.2 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let u = (x as f32 + (sx as f32 + 0.5) / ss as f32) / size as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / ss as f32) / size as f32;
                    let c = shade(u, v, aa);
                    for i in 0..3 {
                        acc[i] += c[i] * c[3];
                    }
                    acc[3] += c[3];
                }
            }
            let n = (ss * ss) as f32;
            let a = acc[3] / n;
            let idx = ((y * size + x) * 4) as usize;
            if a > 0.0 {
                for i in 0..3 {
                    out[idx + i] = ((acc[i] / acc[3]).clamp(0.0, 1.0) * 255.0) as u8;
                }
            }
            out[idx + 3] = (a.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    out
}

fn ico(sizes: &[u32]) -> Vec<u8> {
    let mut images = Vec::new();
    for &s in sizes {
        let rgba = render(s);
        let mut dib = Vec::new();
        // BITMAPINFOHEADER
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&(s as i32).to_le_bytes());
        dib.extend_from_slice(&((s * 2) as i32).to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        let xor_size = s * s * 4;
        let and_row = s.div_ceil(32) * 4;
        dib.extend_from_slice(&(xor_size + and_row * s).to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]);
        for y in (0..s).rev() {
            for x in 0..s {
                let i = ((y * s + x) * 4) as usize;
                dib.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        dib.extend(std::iter::repeat_n(0u8, (and_row * s) as usize));
        images.push((s, dib));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (s, dib) in &images {
        let b = if *s >= 256 { 0u8 } else { *s as u8 };
        out.extend_from_slice(&[b, b, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in images {
        out.extend_from_slice(&dib);
    }
    out
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/pdfium.dll");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    // 128x128 runtime window icon stays sharp across 100%-250% DPI scaling
    fs::write(out.join("icon_128.rgba"), render(128)).unwrap();
    let ico_path = out.join("app.ico");
    // Include exact Windows HiDPI sizes (100/125/150/175/200% for 16/32/48px slots)
    fs::write(&ico_path, ico(&[256, 128, 96, 64, 48, 40, 32, 24, 20, 16])).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set_manifest(MANIFEST);
        res.set("FileDescription", "PDF Text Export");
        res.set("ProductName", "PDF Text Export");
        res.set("CompanyName", "PDF Text Export");
        res.set("LegalCopyright", "Copyright (c) 2026 oxygen-26. MIT License.");
        res.set_language(0x0804);
        if let Err(e) = res.compile() {
            if env::var("PROFILE").as_deref() == Ok("release") {
                panic!("图标资源编译失败: {e}");
            }
            println!("cargo:warning=图标资源编译失败: {e}");
        }
    }
}
