//! Draw the login screen on the GPU and write it to a PNG.
//!
//!   rendertest [uidir] [out.png]
//!
//! This is the vertical slice for the wgpu renderer: real assets, real positions, an atlas, both
//! blend modes, read back to a file so it can be compared against the CPU renderer and against the
//! real client's own screenshot rather than judged by eye.
//!
//! The light-shaft positions come from `login.wzlayout`, generated from the real client's draw
//! list - so if this comes out right, the renderer and the captured layout are both correct.

use std::collections::HashMap;

use render::{Blend, Renderer};

fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = match dec.read_info() {
        Ok(r) => r,
        Err(_) => return (0, 0, Vec::new()),
    };
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = match reader.next_frame(&mut buf) {
        Ok(i) => i,
        Err(_) => return (0, 0, Vec::new()),
    };
    let (w, h) = (info.width, info.height);
    // Normalise everything to straight-alpha RGBA8, which is what the atlas takes.
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => {
            let mut o = Vec::with_capacity((w * h * 4) as usize);
            for p in buf[..info.buffer_size()].chunks_exact(3) {
                o.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            o
        }
        png::ColorType::Grayscale => {
            let mut o = Vec::with_capacity((w * h * 4) as usize);
            for &g in &buf[..info.buffer_size()] {
                o.extend_from_slice(&[g, g, g, 255]);
            }
            o
        }
        png::ColorType::GrayscaleAlpha => {
            let mut o = Vec::with_capacity((w * h * 4) as usize);
            for p in buf[..info.buffer_size()].chunks_exact(2) {
                o.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
            o
        }
        png::ColorType::Indexed => return (0, 0, Vec::new()),
    };
    (w, h, rgba)
}

fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(f) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(rgba);
    }
}

const VW: u32 = 800;
const VH: u32 = 600;
/// Where the login scene sits in the tall front-end backdrop column, and the frame's window on it.
const LOGIN_SCENE_Y: f32 = 1195.0;
const SCENE: (f32, f32, f32, f32) = (98.0, 31.0, 614.0, 461.0);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let uidir = args.first().cloned().unwrap_or_else(|| "crates/web/assets/ui".into());
    let out = args.get(1).cloned().unwrap_or_else(|| "_d3dcap/gpu_login.png".into());

    let mut r = match pollster::block_on(Renderer::headless(VW, VH)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("no GPU: {e}");
            std::process::exit(1);
        }
    };

    // Load every UI sprite into the atlas. Doing the whole set rather than just the few we draw is
    // the point: it shows whether the packer copes with the real asset mix.
    let mut sizes: HashMap<String, (u32, u32)> = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(&uidir) {
        let mut names: Vec<_> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.strip_suffix(".png").map(|s| (s.to_string(), e.path()))
            })
            .collect();
        // Deterministic packing makes the atlas reproducible between runs.
        names.sort();
        for (name, path) in names {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let (w, h, rgba) = decode_png(&bytes);
            if w == 0 || h == 0 {
                continue;
            }
            if r.upload_named(&name, &rgba, w, h).is_some() {
                sizes.insert(name, (w, h));
            }
        }
    }
    println!("{} sprites in {} atlas page(s)", sizes.len(), r.pages());

    r.begin();

    // The scene: one crop out of the tall backdrop, exactly as the real client does it by moving
    // its camera down the same column.
    match r.get("frontbg") {
        Some(bg) => r.sprite_sub(
            bg,
            0.0,
            LOGIN_SCENE_Y,
            SCENE.2,
            SCENE.3,
            SCENE.0,
            SCENE.1,
            0xFFFF_FFFF,
            Blend::Normal,
        ),
        None => eprintln!("warning: no frontbg sprite, the scene will be empty"),
    }

    // The light shafts, additive, at the positions the real client drew them.
    // From login.wzlayout: UI/Login.img/Title/effect/{0,1,2,4,5}/0
    for (name, x, y) in [
        ("titlefx_0_0", 562.0, 2.0),
        ("titlefx_1_0", 409.0, -33.0),
        ("titlefx_2_0", 379.0, -24.0),
        ("titlefx_4_0", 405.0, -22.0),
        ("titlefx_5_0", 439.0, -32.0),
    ] {
        if let Some(t) = r.get(name) {
            // Half the WZ's peak alpha: six overlapping additive shafts blow the sky out.
            r.sprite(t, x, y, 0x78FF_FFFF, Blend::Additive);
        }
    }

    // The storybook border goes over everything.
    if let Some(f) = r.get("frame") {
        r.sprite(f, 0.0, 0.0, 0xFFFF_FFFF, Blend::Normal);
    }

    let (sprites, calls) = r.queued();
    println!("{sprites} sprites in {calls} draw call(s)");

    let target = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d { width: VW, height: VH, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: r.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    r.end(&view, wgpu::Color::BLACK);

    let rgba = r.read_back(&target, VW, VH);
    write_png(&out, VW, VH, &rgba);
    println!("wrote {out}");
}
