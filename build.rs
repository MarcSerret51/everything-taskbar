use std::env;
use std::fs;
use std::path::PathBuf;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.1.0.0" processorArchitecture="*" name="everything-taskbar" type="win32"/>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

/// Renders a crisp anti-aliased magnifying-glass app icon (BGRA bottom-up DIB for .ico).
fn render_icon_bmp(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut pixels = vec![0u8; (size * size * 4) as usize];

    for py in 0..size {
        for px in 0..size {
            // 4x4 supersampling for clean anti-aliased edges.
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let u = (px as f32 + (sx as f32 + 0.5) * 0.25) / s;
                    let v = (py as f32 + (sy as f32 + 0.5) * 0.25) / s;

                    // Rounded squircle badge (Win11 style)
                    let dx = (u - 0.5).abs() - 0.24;
                    let dy = (v - 0.5).abs() - 0.24;
                    let sd_box = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 0.22;

                    if sd_box <= 0.0 {
                        // Smooth orange-amber gradient (nod to Everything!)
                        let t = (u * 0.45 + v * 0.55).clamp(0.0, 1.0);
                        let mut r = 255.0 * (1.0 - t) + 230.0 * t;
                        let mut g = 168.0 * (1.0 - t) + 102.0 * t;
                        let mut b = 36.0 * (1.0 - t) + 14.0 * t;

                        // Magnifying glass ring centered at (0.44, 0.43), radius 0.19
                        let dist_ring = ((u - 0.44).hypot(v - 0.43) - 0.185).abs();
                        // Handle segment from (0.57, 0.56) to (0.74, 0.73)
                        let hx = u - 0.57;
                        let hy = v - 0.56;
                        let proj = ((hx * 0.17 + hy * 0.17) / (0.17 * 0.17 * 2.0)).clamp(0.0, 1.0);
                        let dist_handle = (hx - proj * 0.17).hypot(hy - proj * 0.17);

                        if dist_ring <= 0.045 || dist_handle <= 0.048 {
                            r = 255.0;
                            g = 255.0;
                            b = 255.0;
                        }

                        acc_r += r;
                        acc_g += g;
                        acc_b += b;
                        acc_a += 255.0;
                    }
                }
            }

            let alpha = acc_a / 16.0;
            let (r, g, b) = if acc_a > 0.0 {
                (acc_r / (acc_a / 255.0), acc_g / (acc_a / 255.0), acc_b / (acc_a / 255.0))
            } else {
                (0.0, 0.0, 0.0)
            };

            // ICO BMPs are stored bottom-up in BGRA order.
            let row = (size - 1 - py) as usize;
            let idx = (row * size as usize + px as usize) * 4;
            pixels[idx] = b.clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = g.clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = r.clamp(0.0, 255.0) as u8;
            pixels[idx + 3] = alpha.clamp(0.0, 255.0) as u8;
        }
    }

    // AND mask (1 bit per pixel, rows padded to 4-byte boundary; all 0 since alpha channel is used).
    let mask_stride = ((size + 31) / 32) * 4;
    let mask = vec![0u8; (mask_stride * size) as usize];

    // BITMAPINFOHEADER (40 bytes)
    let mut dib = Vec::with_capacity(40 + pixels.len() + mask.len());
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (color + mask)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&(pixels.len() as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&pixels);
    dib.extend_from_slice(&mask);
    dib
}

fn generate_ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = sizes.iter().map(|&s| (s, render_icon_bmp(s))).collect();
    let count = images.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header (6 bytes)
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6 + (images.len() * 16) as u32;
    for (s, data) in &images {
        let dim = if *s >= 256 { 0u8 } else { *s as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // color count
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &images {
        out.extend_from_slice(data);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let ico_path = out_dir.join("app.ico");
        fs::write(&ico_path, generate_ico(&[16, 32, 48])).expect("failed to write app.ico");

        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set_manifest(MANIFEST);
        res.set("FileDescription", "Everything Quick Search");
        res.set("ProductName", "everything-taskbar");
        res.compile().expect("failed to compile Windows resources");
    }
}
