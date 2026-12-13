use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.3.1".into());
    let win_ver = format!("{}.0", pkg_ver.split(['-', '+']).next().unwrap_or("0.3.1"));

    let ico_path = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("assets")
        .join("gliss.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    // 1. Embed PerMonitorV2 + asInvoker + Windows 11 + Common Controls v6 manifest via MSVC linker.
    let manifest_path = out_dir.join("gliss.manifest");
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{win_ver}" processorArchitecture="*" name="Gliss.Desktop" type="win32"/>
  <description>Gliss - Minimal Frosted Glass Now Playing Fly-In</description>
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
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    </windowsSettings>
  </application>
</assembly>
"#
    );
    fs::write(&manifest_path, manifest).expect("write manifest");

    // 2. Pack multi-resolution assets/gliss.ico into a native Win32 .res file (zero external rc.exe).
    let ico_bytes = fs::read(&ico_path).expect("read assets/gliss.ico");
    let res_path = out_dir.join("gliss_icon.res");
    let res_bytes = ico_to_res(&ico_bytes);
    fs::write(&res_path, res_bytes).expect("write icon res");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

fn ico_to_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "invalid .ico file");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(
        count > 0 && 6usize.saturating_add(count.saturating_mul(16)) <= ico.len(),
        "truncated .ico directory"
    );
    let mut res = Vec::new();
    append_res_record(&mut res, 0, 0, 0, 0, &[]);

    let mut grp = Vec::new();
    grp.extend_from_slice(&0u16.to_le_bytes());
    grp.extend_from_slice(&1u16.to_le_bytes());
    grp.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let off = 6 + i * 16;
        let width = ico[off];
        let height = ico[off + 1];
        let color_count = ico[off + 2];
        let reserved = ico[off + 3];
        let planes = u16::from_le_bytes([ico[off + 4], ico[off + 5]]);
        let bit_count = u16::from_le_bytes([ico[off + 6], ico[off + 7]]);
        let bytes_in_res =
            u32::from_le_bytes([ico[off + 8], ico[off + 9], ico[off + 10], ico[off + 11]]);
        let img_offset =
            u32::from_le_bytes([ico[off + 12], ico[off + 13], ico[off + 14], ico[off + 15]])
                as usize;
        let end = img_offset
            .checked_add(bytes_in_res as usize)
            .expect("ico offset overflow");
        assert!(end <= ico.len(), "truncated .ico image entry {i}");
        let img_data = &ico[img_offset..end];
        let icon_id = (i + 1) as u16;

        append_res_record(&mut res, 3, icon_id, 0x1030, 0x0409, img_data);

        grp.push(width);
        grp.push(height);
        grp.push(color_count);
        grp.push(reserved);
        grp.extend_from_slice(&planes.to_le_bytes());
        grp.extend_from_slice(&bit_count.to_le_bytes());
        grp.extend_from_slice(&bytes_in_res.to_le_bytes());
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
