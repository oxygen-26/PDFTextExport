#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod chrome;
mod docx;
mod i18n;
mod icons;
mod model;
mod ocr;
mod pdf;
mod theme;
mod update;
mod xlsx;

use eframe::egui;
use std::sync::{Arc, OnceLock};

static ICON_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_128.rgba"));

/// Memory-map a font file: pages are shared with the OS file cache and only
/// touched glyph tables become resident, instead of copying ~20 MB per file onto the heap.
fn map_font(path: &std::path::Path) -> Option<egui::epaint::text::Blob> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_SHARE_READ (1): forbid concurrent writers while mapped as &[u8]
    let file = std::fs::OpenOptions::new().read(true).share_mode(1).open(path).ok()?;
    // SAFETY: system font files are mapped read-only without write sharing.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(Arc::new(map))
}

fn system_fonts() -> &'static [(&'static str, egui::epaint::text::Blob, u32)] {
    static FONTS: OnceLock<Vec<(&'static str, egui::epaint::text::Blob, u32)>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        // (file, ttc index, name)
        let candidates = [
            ("msyh.ttc", 1u32, "yahei_ui"),  // Microsoft YaHei UI (Chinese + kana)
            ("YuGothM.ttc", 0, "yu_gothic"), // Japanese
            ("meiryo.ttc", 0, "meiryo"),
            ("simsun.ttc", 0, "simsun"),
            ("malgun.ttf", 0, "malgun"),     // Korean fallback
        ];
        let mut loaded = Vec::new();
        for (file, index, name) in candidates {
            let path = std::path::Path::new(&windir).join("Fonts").join(file);
            if let Some(blob) = map_font(&path) {
                loaded.push((name, blob, index));
            }
        }
        loaded
    })
}

/// DPI tier for bundled Latin monospace hinting (`>= 200%` disables hinting completely).
pub fn font_hinting_tier(ppp: f32) -> bool {
    ppp >= 2.0
}

/// Load system CJK fonts (not bundled, keeps the exe small).
///
/// Windows CJK TrueType fonts (e.g. Microsoft YaHei UI `msyh.ttc`) ship legacy GDI/ClearType
/// bytecode that collapses CJK strokes to thin 1px hairlines under analytical area rasterizers
/// (`vello_cpu`) while leaving Latin strokes 2px thick. Disabling bytecode hinting on system CJK
/// fonts lets `vello_cpu` rasterize the true outlines smoothly with even CJK/Latin weight across
/// 100%-250% scaling (matching DirectWrite Natural Symmetric / Chromium rendering).
pub fn setup_fonts(ctx: &egui::Context, pixels_per_point: f32) {
    use egui::epaint::text::{HintingTarget, SmoothHinting};
    let mut fonts = egui::FontDefinitions::default();
    let high_dpi = font_hinting_tier(pixels_per_point);

    // Bundled Latin fonts (e.g. Hack monospace): light hinting below 200%, unhinted at 200%+
    let latin_target = HintingTarget::Smooth(SmoothHinting {
        light: true,
        symmetric_rendering: true,
        preserve_linear_metrics: true,
    });
    for data in fonts.font_data.values_mut() {
        let tweak = &mut Arc::make_mut(data).tweak;
        tweak.hinting = Some(!high_dpi);
        tweak.hinting_target = latin_target;
    }

    for (i, (name, blob, index)) in system_fonts().iter().enumerate() {
        let mut data = egui::FontData::from_blob(Arc::clone(blob), *index);
        data.tweak.hinting = Some(false);
        fonts.font_data.insert((*name).to_string(), Arc::new(data));
        let prop = fonts.families.entry(egui::FontFamily::Proportional).or_default();
        // First Chinese font goes first (consistent CJK/Latin look); others are fallbacks
        if i == 0 {
            prop.insert(0, (*name).to_string());
        } else {
            prop.push((*name).to_string());
        }
        fonts.families.entry(egui::FontFamily::Monospace).or_default().push((*name).to_string());
    }
    ctx.set_fonts(fonts);
}

/// GPU setup: DX12 only. The default also initializes the Vulkan and GL backends, which
/// costs ~30-40 MB of private memory for nothing; DX12 ships with every Windows 10+
/// (with the WARP software adapter as fallback), which WinRT OCR requires anyway.
/// (The low-power GPU was measured to use *more* process RAM: iGPU memory is system RAM.)
/// WGPU_BACKEND still overrides for troubleshooting.
fn wgpu_options() -> eframe::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuSetup, wgpu};
    let mut cfg = eframe::WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(setup) = &mut cfg.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::DX12);
        // Small allocator blocks: the default (Performance) reserves large GPU/upload heaps up front,
        // ~155 MB of extra process commit for an app that holds only a few textures.
        let base = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor =
            Arc::new(move |adapter| wgpu::DeviceDescriptor { memory_hints: wgpu::MemoryHints::MemoryUsage, ..base(adapter) });
    }
    cfg
}

fn main() -> eframe::Result {
    let icon = egui::IconData { rgba: ICON_RGBA.to_vec(), width: 128, height: 128 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PDF Text Export")
            .with_app_id("pdft")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([1060.0, 660.0])
            .with_icon(Arc::new(icon))
            // Immersive: no system title bar; the app top bar handles drag, double-click maximize and window buttons
            .with_decorations(false)
            .with_drag_and_drop(true),
        centered: true,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "PDFT", // Persistence dir name; keep unchanged to reuse old settings
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx, cc.egui_ctx.pixels_per_point());
            chrome::install(cc);
            Ok(Box::new(app::App::new(cc)))
        }),
    )
}
