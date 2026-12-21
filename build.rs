fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if !cfg!(windows) || std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        // Cross-checking from a non-Windows host: compile-check make_icon_ico here too so
        // non-MSVC checks catch errors, and skip invoking the Windows Resource Compiler (rc.exe).
        let _ = make_icon_ico();
        return;
    }
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo");
    let icon_path = std::path::Path::new(&out_dir).join("freedive.ico");
    std::fs::write(&icon_path, make_icon_ico()).expect("write generated Freedive icon");

    winresource::WindowsResource::new()
        .set_icon(icon_path.to_str().expect("UTF-8 OUT_DIR"))
        .set("ProductName", "Freedive")
        .set("FileDescription", "Freedive standalone Windows control assistant")
        .set("CompanyName", "Freedive")
        .set_manifest(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.1.0.0" name="Freedive.Standalone" type="win32"/>
  <description>Freedive</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>"#,
        )
        .compile()
        .expect("compile Windows icon and application manifest");
}

/// Generate a valid multi-resolution 32-bit RGBA `.ico` purely in Rust.
/// The logo is a deep ocean-blue circle with a bright turquoise dive wave.
fn make_icon_ico() -> Vec<u8> {
    let sizes = [16u32, 32, 64, 128, 256];
    let mut images = Vec::new();
    for &s in &sizes {
        let mut bgra = Vec::with_capacity((s * s * 4) as usize);
        let c = (s as f32 - 1.0) / 2.0;
        let r = s as f32 * 0.46;
        for y in 0..s {
            for x in 0..s {
                let dx = x as f32 - c;
                let dy = y as f32 - c;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= r {
                    // Vertical gradient from #0f2038 to #142d4c.
                    let t = y as f32 / s as f32;
                    let mut col = [
                        (38.0 + 10.0 * t) as u8, // B
                        (24.0 + 24.0 * t) as u8, // G
                        (15.0 + 8.0 * t) as u8,  // R
                        255u8,
                    ];
                    // Swooping cyan/teal wave across the disc.
                    let nx = dx / r;
                    let wave_y = (s as f32 * 0.08) + ((nx * 2.4).sin() * s as f32 * 0.14) - nx * s as f32 * 0.16;
                    let dist_wave = (y as f32 - (c + wave_y)).abs();
                    if dist_wave < s as f32 * 0.085 && dy > -(s as f32) * 0.22 {
                        col = [205, 210, 45, 255]; // #2dd2cd BGRA
                    }
                    // Bright highlight bubble above the wave.
                    let bx = dx + r * 0.34;
                    let by = dy + r * 0.34;
                    if (bx * bx + by * by).sqrt() < r * 0.14 {
                        col = [235, 238, 120, 255];
                    }
                    bgra.extend_from_slice(&col);
                } else {
                    bgra.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }

        let header_size = 40u32;
        let xor_bytes = bgra.len() as u32;
        let mask_stride = ((s + 31) / 32) * 4;
        let and_mask = vec![0u8; (mask_stride * s) as usize];
        let image_size = header_size + xor_bytes + and_mask.len() as u32;

        let mut image = Vec::with_capacity(image_size as usize);
        image.extend_from_slice(&header_size.to_le_bytes());
        image.extend_from_slice(&(s as i32).to_le_bytes());
        image.extend_from_slice(&((s * 2) as i32).to_le_bytes()); // ICO height doubles (XOR + AND)
        image.extend_from_slice(&1u16.to_le_bytes());
        image.extend_from_slice(&32u16.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&xor_bytes.to_le_bytes());
        image.extend_from_slice(&[0; 16]);
        // Bottom-up rows.
        for row in (0..s).rev() {
            let start = (row * s * 4) as usize;
            image.extend_from_slice(&bgra[start..start + (s * 4) as usize]);
        }
        image.extend_from_slice(&and_mask);
        images.push(image);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (idx, img) in images.iter().enumerate() {
        let s = sizes[idx] as u8; // 256 wraps to 0, the ICO convention.
        out.push(s);
        out.push(s);
        out.push(0); // colors
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in &images {
        out.extend_from_slice(img);
    }
    out
}
