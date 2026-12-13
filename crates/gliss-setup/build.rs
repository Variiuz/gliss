use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".into());

    let release_bin = workspace_root.join("target").join("release").join("gliss.exe");
    let debug_bin = workspace_root.join("target").join("debug").join("gliss.exe");

    println!("cargo:rerun-if-changed={}", release_bin.display());
    println!("cargo:rerun-if-changed={}", debug_bin.display());

    let payload_path = if profile == "release" {
        if !release_bin.exists() {
            panic!(
                "Missing {}. Build `gliss` first: `cargo build --release -p gliss` (or run `.\\build.ps1`).",
                release_bin.display()
            );
        }
        release_bin
    } else if release_bin.exists() {
        release_bin
    } else if debug_bin.exists() {
        debug_bin
    } else {
        // Placeholder only for cold `cargo check` / `cargo test` before `gliss` is compiled.
        let placeholder = out_dir.join("gliss_placeholder.bin");
        fs::write(&placeholder, b"").expect("write placeholder");
        placeholder
    };

    println!("cargo:rustc-env=GLISS_PAYLOAD_PATH={}", payload_path.display());

    // 1. Embed PerMonitorV2 + Windows 11 + Common Controls v6 manifest (asInvoker, zero UAC).
    let manifest_path = out_dir.join("gliss_setup.manifest");
    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.1.0.0" processorArchitecture="*" name="Gliss.Setup" type="win32"/>
  <description>Gliss Installer</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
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

    // 2. Embed matching Gliss icon resource.
    let res_path = out_dir.join("gliss_setup_icon.res");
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
    append_res_record(&mut res, 0, 0, 0, 0, &[]);

    let mut group_entries = Vec::new();
    for (idx, &size) in sizes.iter().enumerate() {
        let icon_id = (idx + 1) as u16;
        let dib = render_gliss_icon_dib(size);
        append_res_record(&mut res, 3, icon_id, 0x1030, 0x0409, &dib);
        group_entries.push((size, dib.len() as u32, icon_id));
    }

    let mut grp = Vec::new();
    grp.extend_from_slice(&0u16.to_le_bytes());
    grp.extend_from_slice(&1u16.to_le_bytes());
    grp.extend_from_slice(&(group_entries.len() as u16).to_le_bytes());
    for (size, bytes_len, icon_id) in group_entries {
        let dim = if size >= 256 { 0u8 } else { size as u8 };
        grp.push(dim);
        grp.push(dim);
        grp.push(0);
        grp.push(0);
        grp.extend_from_slice(&1u16.to_le_bytes());
        grp.extend_from_slice(&32u16.to_le_bytes());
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
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&mem_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn render_gliss_icon_dib(size: u32) -> Vec<u8> {
    let w = size as i32;
    let h = size as i32;
    let xor_len = (size * size * 4) as usize;
    let and_stride = (((size + 31) / 32) * 4) as usize;
    let and_len = and_stride * (size as usize);

    let mut buf = Vec::with_capacity(40 + xor_len + and_len);
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&w.to_le_bytes());
    buf.extend_from_slice(&(h * 2).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&32u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&(xor_len as u32).to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let mut and_mask = vec![0u8; and_len];
    for row in (0..size).rev() {
        let and_row_offset = ((size - 1 - row) as usize) * and_stride;
        for col in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;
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
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn sample_gliss_emblem(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let body_sdf = sdf_rounded_box(u, v, 0.88, 0.88, 0.36);
    if body_sdf > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let t = (v + 1.0) * 0.5;
    let mut r = 0.075 + 0.025 * (1.0 - t);
    let mut g = 0.086 + 0.032 * (1.0 - t);
    let mut b = 0.115 + 0.040 * (1.0 - t);

    let glow_d = ((u * 0.9).powi(2) + ((v + 0.12) * 1.1).powi(2)).sqrt();
    let glow = (1.0 - glow_d / 1.1).clamp(0.0, 1.0).powi(2);
    r += 0.05 * glow;
    g += 0.24 * glow;
    b += 0.18 * glow;

    if body_sdf > -0.075 {
        let rim = (0.34 * (1.0 - t * 0.72)).clamp(0.06, 0.36);
        r = r * (1.0 - rim) + rim;
        g = g * (1.0 - rim) + rim;
        b = b * (1.0 - rim) + rim;
    }

    let bars = [(-0.34f32, 0.24f32), (0.0f32, 0.44f32), (0.34f32, 0.31f32)];
    for (bx, half_h) in bars {
        if sdf_rounded_box(u - bx, v, 0.095, half_h, 0.095) <= 0.0 {
            let bar_t = ((v + half_h) / (2.0 * half_h)).clamp(0.0, 1.0);
            return (
                0.96 - 0.18 * bar_t,
                0.99 - 0.03 * bar_t,
                0.98 - 0.16 * bar_t,
                1.0,
            );
        }
    }
    (r, g, b, 1.0)
}
