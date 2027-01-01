//! Simulasi ponsel di desktop, hanya build debug: `TABULAR_SIM_DEVICE=393x852` membuka
//! jendela seukuran layar itu dengan layout sentuh, safe area, dan tanpa title bar macOS,
//! supaya tampilan iPhone/iPad bisa diperiksa tanpa perangkat.
//!
//! Perintah tambahan untuk `TABULAR_DEV_COMMANDS`:
//! - `Dev: Tap 120,300` (titik layar)
//! - `Dev: Type SELECT 1`
//! - `Dev: Keyboard on` / `off` (ruang keyboard layar)
//! - `Dev: Hostkey new` / `changed` (dialog kunci server SSH)
//! - `Dev: Wait ms` (beri waktu untuk pekerjaan latar)
//! - `Dev: Screenshot /path/gambar.png`, `Dev: Quit`

use eframe::egui;

#[cfg(all(debug_assertions, not(any(target_os = "ios", target_os = "android"))))]
mod imp {
    use super::egui;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    static KEYBOARD: AtomicBool = AtomicBool::new(false);
    static SHOT: Mutex<Option<String>> = Mutex::new(None);
    /// Piksel gambar per titik layar.
    const SCALE: f32 = 2.0;

    pub fn size() -> Option<egui::Vec2> {
        static SIZE: OnceLock<Option<egui::Vec2>> = OnceLock::new();
        *SIZE.get_or_init(|| {
            let value = std::env::var("TABULAR_SIM_DEVICE").ok()?;
            let (w, h) = value.split_once('x')?;
            Some(egui::vec2(w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
    }

    /// Safe area dan keyboard iPhone berponi; di iPad hanya status bar dan home indicator.
    fn insets(screen: egui::Vec2, keyboard: bool) -> egui::epaint::MarginF32 {
        let phone = screen.x.min(screen.y) < 500.0;
        let portrait = screen.y > screen.x;
        let (side, top, bottom) = match (phone, portrait) {
            (true, true) => (0.0, 59.0, 34.0),
            (true, false) => (59.0, 0.0, 21.0),
            _ => (0.0, 24.0, 20.0),
        };
        let keys = if portrait { 336.0 } else { 209.0 };
        egui::epaint::MarginF32 {
            left: side,
            right: side,
            top,
            bottom: if keyboard { keys } else { bottom },
        }
    }

    /// Gambar CPU dari keluaran egui: tidak butuh layar menyala atau izin perekaman.
    /// Paint callback (mis. tile peta di GPU) tidak tergambar.
    struct Sim {
        screen: egui::Vec2,
        textures: HashMap<egui::TextureId, egui::ColorImage>,
    }

    impl egui::Plugin for Sim {
        fn debug_name(&self) -> &'static str {
            "tabular_phone_sim"
        }

        fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
            let keyboard = KEYBOARD.load(Ordering::Relaxed);
            input.safe_area_insets = Some(egui::SafeAreaInsets(insets(self.screen, keyboard)));
            crate::touch_input::set_keyboard_visible(ctx, keyboard);
        }

        fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
            for (id, deltas) in &output.textures_delta.set {
                for delta in deltas {
                    let egui::ImageData::Color(image) = &delta.image;
                    match (delta.pos, self.textures.get_mut(id)) {
                        (Some([x0, y0]), Some(target)) => {
                            for y in 0..image.size[1] {
                                for x in 0..image.size[0] {
                                    target[(x0 + x, y0 + y)] = image[(x, y)];
                                }
                            }
                        }
                        _ => {
                            self.textures.insert(*id, egui::ColorImage::clone(image));
                        }
                    }
                }
            }
            let path = SHOT.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(path) = path {
                let meshes = ctx.tessellate(output.shapes.clone(), SCALE);
                save(&rasterize(self.screen, &meshes, &self.textures), &path);
            }
        }
    }

    fn rasterize(
        screen: egui::Vec2,
        primitives: &[egui::ClippedPrimitive],
        textures: &HashMap<egui::TextureId, egui::ColorImage>,
    ) -> egui::ColorImage {
        let size = [(screen.x * SCALE) as usize, (screen.y * SCALE) as usize];
        let mut out = egui::ColorImage::filled(size, egui::Color32::BLACK);
        for primitive in primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
                continue;
            };
            let Some(texture) = textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = primitive.clip_rect * SCALE;
            for t in mesh.indices.as_chunks::<3>().0 {
                triangle(
                    &mut out,
                    clip,
                    texture,
                    t.map(|i| &mesh.vertices[i as usize]),
                );
            }
        }
        out
    }

    fn triangle(
        out: &mut egui::ColorImage,
        clip: egui::Rect,
        texture: &egui::ColorImage,
        v: [&egui::epaint::Vertex; 3],
    ) {
        let p = v.map(|v| v.pos * SCALE);
        let edge = |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| {
            (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
        };
        let area = edge(p[0], p[1], p[2]);
        if area == 0.0 {
            return;
        }
        let bounds =
            egui::Rect::from_points(&p)
                .intersect(clip)
                .intersect(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(out.size[0] as f32, out.size[1] as f32),
                ));
        if !bounds.is_positive() {
            return;
        }
        for y in bounds.top() as usize..(bounds.bottom().ceil() as usize).min(out.size[1]) {
            for x in bounds.left() as usize..(bounds.right().ceil() as usize).min(out.size[0]) {
                let c = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                let w = [
                    edge(p[1], p[2], c) / area,
                    edge(p[2], p[0], c) / area,
                    edge(p[0], p[1], c) / area,
                ];
                if w.iter().any(|w| *w < 0.0) {
                    continue;
                }
                let mix = |f: fn(&egui::epaint::Vertex) -> f32| -> f32 {
                    (0..3).map(|i| f(v[i]) * w[i]).sum()
                };
                let tx = (mix(|v| v.uv.x) * texture.size[0] as f32) as usize;
                let ty = (mix(|v| v.uv.y) * texture.size[1] as f32) as usize;
                let texel =
                    texture[(tx.min(texture.size[0] - 1), ty.min(texture.size[1] - 1))].to_array();
                let color = [
                    mix(|v| f32::from(v.color.r())),
                    mix(|v| f32::from(v.color.g())),
                    mix(|v| f32::from(v.color.b())),
                    mix(|v| f32::from(v.color.a())),
                ];
                // Warna egui sudah premultiplied: hasil = sumber + tujuan * (1 - alpha).
                let src: [f32; 4] = std::array::from_fn(|i| color[i] * f32::from(texel[i]) / 255.0);
                let old = out[(x, y)].to_array();
                let keep = 1.0 - src[3] / 255.0;
                let mixed: [u8; 4] =
                    std::array::from_fn(|i| (src[i] + f32::from(old[i]) * keep).min(255.0) as u8);
                out[(x, y)] =
                    egui::Color32::from_rgba_premultiplied(mixed[0], mixed[1], mixed[2], 255);
            }
        }
    }

    fn save(image: &egui::ColorImage, path: &str) {
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
        let (w, h) = (image.size[0] as u32, image.size[1] as u32);
        let Some(buffer) = image::RgbaImage::from_raw(w, h, bytes) else {
            return;
        };
        match buffer.save(path) {
            Ok(()) => log::info!("[DEV] screenshot saved to {path}"),
            Err(e) => log::warn!("[DEV] screenshot {path} failed: {e}"),
        }
    }

    pub fn install(ctx: &egui::Context) {
        if let Some(size) = size() {
            ctx.add_plugin(Sim {
                screen: size,
                textures: HashMap::new(),
            });
        }
    }

    fn numbers(text: &str) -> Vec<f32> {
        text.split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect()
    }

    /// Jalankan satu perintah `Dev: …`; `false` bila bukan milik modul ini.
    pub fn run(ctx: &egui::Context, command: &str) -> bool {
        let Some(rest) = command.strip_prefix("Dev: ") else {
            return false;
        };
        let (name, arg) = rest.split_once(' ').unwrap_or((rest, ""));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match (name, numbers(arg).as_slice()) {
            ("Tap", [x, y]) => {
                let pos = egui::pos2(*x, *y);
                crate::touch_input::queue_events(
                    ctx,
                    [
                        egui::Event::PointerMoved(pos),
                        button(pos, true),
                        button(pos, false),
                        egui::Event::PointerGone,
                    ],
                );
            }
            ("Type", _) => {
                crate::touch_input::queue_events(ctx, [egui::Event::Text(arg.to_string())]);
            }
            ("Keyboard", _) => KEYBOARD.store(arg == "on", Ordering::Relaxed),
            ("Screenshot", _) => {
                *SHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(arg.to_string());
            }
            // Frame simulasi selesai dalam ~1 ms; beri waktu untuk pekerjaan latar.
            ("Wait", [ms]) => std::thread::sleep(std::time::Duration::from_millis(*ms as u64)),
            ("Wait", _) => {}
            // Dialog kunci server SSH; di desktop tunnel memakai OpenSSH yang tidak bertanya.
            ("Hostkey", _) => crate::ssh_host_keys::request(crate::ssh_host_keys::HostKeyPrompt {
                connection_id: None,
                host: "bastion.example.com:22".into(),
                key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA".into(),
                previous: (arg == "changed")
                    .then(|| "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTIt".into()),
            }),
            ("Quit", _) => std::process::exit(0),
            _ => log::warn!("[DEV] unknown command {command:?}"),
        }
        true
    }
}

#[cfg(not(all(debug_assertions, not(any(target_os = "ios", target_os = "android")))))]
mod imp {
    use super::egui;

    pub fn size() -> Option<egui::Vec2> {
        None
    }

    pub fn install(_ctx: &egui::Context) {}
}

pub use imp::*;
