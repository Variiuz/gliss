use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // 1. Embed PerMonitorV2 + Windows 11 + Common Controls v6 manifest via MSVC linker
    let manifest_path = out_dir.join("gliss.manifest");
    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.1.0.0" processorArchitecture="*" name="Gliss.Desktop" type="win32"/>
  <description>Gliss - Minimal Now Playing Fly-In</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
                        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    </windowsSettings>
  </application>
</assembly>
"#;
    fs::write(&manifest_path, manifest).expect("write manifest");

    // 2. Generate sleek multi-size dark glass Gliss icon (.res) in pure Rust
    let res_path = out_dir.join("gliss_icon.res");
    let res_bytes = build_icon_res(&[16, 24, 32, 48, 64]);
    fs::write(&res_path, res_bytes).expect("write icon res");

    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
        manifest_path.display()
    );
    println!("cargo:rustc-link-arg={}", res_path.display());
}

fn build_icon_res(sizes: &[u32]) -> Vec<u8> {
    let mut res = Vec::new();
    // Standard 32-byte empty header record
    append_res_record(&mut res, 0, 0, 0, 0, &[]);

    let mut group_entries = Vec::new();
    for (idx, &size) in sizes.iter().enumerate() {
        let icon_id = (idx + 1) as u16;
        let dib = render_gliss_icon_dib(size);
        append_res_record(&mut res, 3, icon_id, 0x1030, 0x0409, &dib); // RT_ICON = 3
        group_entries.push((size, dib.len() as u32, icon_id));
    }

    // RT_GROUP_ICON = 14, ID = 1
    let mut grp = Vec::new();
    grp.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    grp.extend_from_slice(&1u16.to_le_bytes()); // idType = ICO
    grp.extend_from_slice(&(group_entries.len() as u16).to_le_bytes());
    for (size, bytes_len, icon_id) in group_entries {
        let dim = if size >= 256 { 0u8 } else { size as u8 };
        grp.push(dim);
        grp.push(dim);
        grp.push(0); // color count
        grp.push(0); // reserved
        grp.extend_from_slice(&1u16.to_le_bytes()); // planes
        grp.extend_from_slice(&32u16.to_le_bytes()); // bit count
        grp.extend_from_slice(&bytes_len.to_le_bytes());
        grp.extend_from_slice(&icon_id.to_le_bytes());
    }
    append_res_record(&mut res, 14, 1, 0x1030, 0x0409, &grp);
    res
}

fn append_res_record(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    mem_flags: u16,
    lang_id: u16,
    data: &[u8],
) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// Renders a sleek dark rounded-squircle Gliss emblem with luminous 3-bar soundwave (4x4 supersampled).
fn render_gliss_icon_dib(size: u32) -> Vec<u8> {
    let w = size as i32;
    let h = size as i32;
    let xor_len = (size * size * 4) as usize;
    let and_stride = (((size + 31) / 32) * 4) as usize;
    let and_len = and_stride * (size as usize);

    let mut buf = Vec::with_capacity(40 + xor_len + and_len);
    // BITMAPINFOHEADER
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&w.to_le_bytes());
    buf.extend_from_slice(&(h * 2).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&32u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    buf.extend_from_slice(&(xor_len as u32).to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let mut and_mask = vec![0u8; and_len];

    // Bottom-up scanlines
    for row in (0..size).rev() {
        let and_row_offset = ((size - 1 - row) as usize) * and_stride;
        for col in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            // 4x4 supersampling for crisp anti-aliased edges at every DPI
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((col as f32 + (sx as f32 + 0.5) * 0.25) / size as f32) * 2.0 - 1.0;
                    let v = ((row as f32 + (sy as f32 + 0.5) * 0.25) / size as f32) * 2.0 - 1.0;
                    let (r, g, b, a) = sample_gliss_emblem(u, v);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let a = (acc_a / 16.0).clamp(0.0, 1.0);
            let (r, g, b) = if acc_a > 1e-4 {
                (
                    (acc_r / acc_a).clamp(0.0, 1.0),
                    (acc_g / acc_a).clamp(0.0, 1.0),
                    (acc_b / acc_a).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };

            let alpha_u8 = (a * 255.0 + 0.5) as u8;
            buf.push((b * 255.0 + 0.5) as u8);
            buf.push((g * 255.0 + 0.5) as u8);
            buf.push((r * 255.0 + 0.5) as u8);
            buf.push(alpha_u8);

            if alpha_u8 == 0 {
                let byte_idx = and_row_offset + (col as usize / 8);
                let bit_idx = 7 - (col % 8);
                and_mask[byte_idx] |= 1 << bit_idx;
            }
        }
    }

    buf.extend_from_slice(&and_mask);
    buf
}

fn sdf_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let out_len = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_len = qx.max(qy).min(0.0);
    out_len + in_len - r
}

fn sample_gliss_emblem(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let body_sdf = sdf_rounded_box(u, v, 0.88, 0.88, 0.36);
    if body_sdf > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Deep obsidian dark glass gradient + subtle emerald/cyan aura
    let t = (v + 1.0) * 0.5;
    let mut r = 0.075 + 0.025 * (1.0 - t);
    let mut g = 0.086 + 0.032 * (1.0 - t);
    let mut b = 0.115 + 0.040 * (1.0 - t);

    // Subtle soft radial glow centered slightly above middle
    let glow_d = ((u * 0.9).powi(2) + ((v + 0.12) * 1.1).powi(2)).sqrt();
    let glow = (1.0 - glow_d / 1.1).clamp(0.0, 1.0).powi(2);
    r += 0.05 * glow;
    g += 0.24 * glow;
    b += 0.18 * glow;

    // Top-lit specular glass rim
    if body_sdf > -0.075 {
        let rim_strength = (0.34 * (1.0 - t * 0.72)).clamp(0.06, 0.36);
        r = r * (1.0 - rim_strength) + 1.0 * rim_strength;
        g = g * (1.0 - rim_strength) + 1.0 * rim_strength;
        b = b * (1.0 - rim_strength) + 1.0 * rim_strength;
    }

    // Minimal luminous 3-bar capsule wave (centered)
    let bars = [(-0.34f32, 0.24f32), (0.0f32, 0.44f32), (0.34f32, 0.31f32)];
    for (bx, half_h) in bars {
        let d = sdf_rounded_box(u - bx, v, 0.095, half_h, 0.095);
        if d <= 0.0 {
            let bar_t = ((v + half_h) / (2.0 * half_h)).clamp(0.0, 1.0);
            // Crisp white-to-mint subtle gradient
            let br = 0.96 - 0.18 * bar_t;
            let bg = 0.99 - 0.03 * bar_t;
            let bb = 0.98 - 0.16 * bar_t;
            return (br, bg, bb, 1.0);
        }
    }

    (r, g, b, 1.0)
}
