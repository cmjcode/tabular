//! Logika input sentuh/iPad yang tidak bergantung pada UIKit, supaya bisa diuji di
//! semua platform. Jembatan UIKit-nya ada di `platform_ios.rs`.

use eframe::egui;
use std::collections::HashMap;

/// Jeda sebelum tombol yang ditahan mulai berulang, lalu jarak antar ulangan (detik).
const REPEAT_DELAY: f64 = 0.4;
const REPEAT_INTERVAL: f64 = 0.04;
/// Frame yang terlambat tidak mengejar semua ulangan yang terlewat.
const MAX_REPEATS_PER_FRAME: usize = 3;

/// Pengulangan tombol keyboard fisik. iPadOS hanya mengirim satu `pressesBegan`
/// walau tombol ditahan (ulangan hanya ada untuk tombol penghasil teks).
#[derive(Default)]
pub struct KeyRepeater {
    /// Tombol tertahan: modifier saat ditekan dan waktu ulangan berikutnya.
    held: HashMap<egui::Key, (egui::Modifiers, f64)>,
}

impl KeyRepeater {
    fn repeats(key: egui::Key) -> bool {
        use egui::Key::*;
        matches!(
            key,
            ArrowUp
                | ArrowDown
                | ArrowLeft
                | ArrowRight
                | PageUp
                | PageDown
                | Delete
                | Backspace
                | Enter
                | Tab
        )
    }

    /// Perbarui status dari event frame ini dan tambahkan event ulangan. Nilai balik:
    /// detik sampai ulangan berikutnya, bila masih ada tombol yang ditahan.
    pub fn process(&mut self, now: f64, events: &mut Vec<egui::Event>) -> Option<f64> {
        for event in events.iter() {
            if let egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } = event
                && Self::repeats(*key)
            {
                if *pressed {
                    self.held.insert(*key, (*modifiers, now + REPEAT_DELAY));
                } else {
                    self.held.remove(key);
                }
            }
        }
        for (key, (modifiers, next)) in &mut self.held {
            let mut sent = 0;
            while *next <= now && sent < MAX_REPEATS_PER_FRAME {
                events.push(egui::Event::Key {
                    key: *key,
                    physical_key: None,
                    pressed: true,
                    repeat: true,
                    modifiers: *modifiers,
                });
                *next += REPEAT_INTERVAL;
                sent += 1;
            }
            if *next <= now {
                *next = now + REPEAT_INTERVAL;
            }
        }
        self.held
            .values()
            .map(|(_, next)| (next - now).max(0.0))
            .min_by(f64::total_cmp)
    }

    /// Jendela kehilangan fokus: event lepas tidak akan datang.
    pub fn clear(&mut self) {
        self.held.clear();
    }
}

/// Betulkan modifier event iOS. Patch winit melaporkan Cmd sebagai Control, dan
/// egui-winit menganggap Control sebagai `command` di luar macOS; hasil akhirnya harus
/// sama dengan di Mac (Cmd = `command` + `mac_cmd`, Control = `ctrl` saja).
pub fn fix_modifiers(events: &mut [egui::Event], command_held: bool) {
    for event in events {
        let modifiers = match event {
            egui::Event::Key { modifiers, .. }
            | egui::Event::PointerButton { modifiers, .. }
            | egui::Event::MouseWheel { modifiers, .. }
            | egui::Event::ModifiersChanged(modifiers) => modifiers,
            _ => continue,
        };
        if modifiers.ctrl && !modifiers.mac_cmd {
            modifiers.command = command_held;
            modifiers.mac_cmd = command_held;
            modifiers.ctrl = !command_held;
        }
    }
}

const KEYBOARD_VISIBLE: &str = "touch_keyboard_visible";

pub fn set_keyboard_visible(ctx: &egui::Context, visible: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(KEYBOARD_VISIBLE), visible));
}

/// Keyboard layar sedang menutupi bagian bawah jendela. Selalu `false` di desktop.
pub fn keyboard_visible(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new(KEYBOARD_VISIBLE)).unwrap_or(false))
}

/// Event yang disisipkan di awal frame berikutnya, sehingga melewati jalur yang persis
/// sama dengan keyboard sungguhan (fokus, autocomplete, multi-cursor, Vim).
#[derive(Default)]
struct EventQueue(Vec<egui::Event>);

impl egui::Plugin for EventQueue {
    fn debug_name(&self) -> &'static str {
        "tabular_event_queue"
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        input.events.append(&mut self.0);
    }
}

pub fn queue_events(ctx: &egui::Context, events: impl IntoIterator<Item = egui::Event>) {
    ctx.plugin_or_default::<EventQueue>()
        .lock()
        .0
        .extend(events);
    ctx.request_repaint();
}

/// Tekan lalu lepas satu tombol di frame berikutnya.
pub fn queue_key(ctx: &egui::Context, key: egui::Key, modifiers: egui::Modifiers) {
    queue_events(
        ctx,
        [true, false].map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }),
    );
}

/// Bagian bawah jendela (pt) yang tertutup keyboard layar.
///
/// `keyboard` dan `window` memakai koordinat layar yang sama. Keyboard mengambang atau
/// terbelah tidak menempel tepi bawah layar, jadi tidak dianggap menutupi apa pun.
pub fn keyboard_overlap(keyboard: egui::Rect, window: egui::Rect, screen_bottom: f32) -> f32 {
    let docked = keyboard.bottom() >= screen_bottom - 1.0;
    let crosses = keyboard.intersects(window);
    if !docked || !crosses || keyboard.height() <= 0.0 {
        return 0.0;
    }
    (window.bottom() - keyboard.top()).clamp(0.0, window.height())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, Rect, pos2};

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn held_arrow_repeats_after_the_delay_until_released() {
        let mut r = KeyRepeater::default();
        let mut ev = vec![key(Key::ArrowDown, true)];
        assert!(r.process(0.0, &mut ev).is_some());
        assert_eq!(ev.len(), 1);

        let mut ev = vec![];
        r.process(0.2, &mut ev);
        assert!(ev.is_empty(), "still inside the delay");

        r.process(0.41, &mut ev);
        assert!(matches!(
            ev[..],
            [Event::Key { key: Key::ArrowDown, pressed: true, repeat: true, modifiers, .. }]
                if modifiers == Modifiers::NONE
        ));

        let mut ev = vec![key(Key::ArrowDown, false)];
        assert_eq!(r.process(0.5, &mut ev), None);
        assert_eq!(ev.len(), 1);
    }

    #[test]
    fn a_stalled_frame_does_not_replay_every_missed_repeat() {
        let mut r = KeyRepeater::default();
        r.process(0.0, &mut vec![key(Key::ArrowUp, true)]);
        let mut ev = vec![];
        r.process(10.0, &mut ev);
        assert_eq!(ev.len(), MAX_REPEATS_PER_FRAME);
        let mut ev = vec![];
        r.process(10.001, &mut ev);
        assert!(ev.is_empty());
    }

    #[test]
    fn soft_keyboard_taps_and_shortcut_letters_never_repeat() {
        let mut r = KeyRepeater::default();
        let mut tap = vec![key(Key::Enter, true), key(Key::Enter, false)];
        assert_eq!(r.process(0.0, &mut tap), None);
        let mut s = vec![key(Key::S, true)];
        assert_eq!(r.process(0.0, &mut s), None);
    }

    #[test]
    fn command_and_control_are_told_apart() {
        let as_reported = Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        };
        let event = |modifiers| Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let mut ev = [event(as_reported)];
        fix_modifiers(&mut ev, true);
        let cmd = Modifiers {
            mac_cmd: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        };
        assert_eq!(ev[0], event(cmd));

        let mut ev = [event(as_reported)];
        fix_modifiers(&mut ev, false);
        assert_eq!(ev[0], event(Modifiers::CTRL | Modifiers::SHIFT));
    }

    #[test]
    fn queued_events_arrive_in_the_next_frame_once() {
        let ctx = egui::Context::default();
        let frame = |ctx: &egui::Context| {
            let mut seen = 0;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                seen = ui.input(|i| i.num_presses(Key::Tab));
            });
            out.textures_delta.clear();
            seen
        };
        queue_key(&ctx, Key::Tab, Modifiers::NONE);
        assert_eq!(frame(&ctx), 1);
        assert_eq!(frame(&ctx), 0);
    }

    #[test]
    fn keyboard_overlap_cases() {
        let screen_h = 1000.0;
        let window = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 1000.0));
        let docked = Rect::from_min_max(pos2(0.0, 650.0), pos2(800.0, 1000.0));
        assert_eq!(keyboard_overlap(docked, window, screen_h), 350.0);

        // Stage Manager: jendela berhenti di atas tepi bawah layar.
        let small = Rect::from_min_max(pos2(100.0, 100.0), pos2(600.0, 800.0));
        assert_eq!(keyboard_overlap(docked, small, screen_h), 150.0);

        let floating = Rect::from_min_max(pos2(400.0, 500.0), pos2(700.0, 750.0));
        assert_eq!(keyboard_overlap(floating, window, screen_h), 0.0);

        let hidden = Rect::from_min_max(pos2(0.0, 1000.0), pos2(800.0, 1350.0));
        assert_eq!(keyboard_overlap(hidden, window, screen_h), 0.0);
    }
}
