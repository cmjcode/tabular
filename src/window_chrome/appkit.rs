//! Panggilan AppKit untuk title bar terintegrasi: memindah tombol jendela
//! standar, membaca setelan double-click, dan menangani klik pada header.
//! Diporting dari `fastframe-titlebar` (MIT), lihat `super`.

use std::collections::HashMap;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSEvent, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindowButton, NSWindowOrderingMode, NSWorkspace,
};
use objc2_foundation::{NSString, NSUserDefaults};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Pindahkan tombol standar jendela milik `frame` ke dalam bar setinggi
/// `height` point AppKit, tombol close `left` point dari tepi kiri.
pub(super) fn align(frame: &eframe::Frame, height: f64, left: f64) {
    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: eframe memberi NSView yang masih hidup, dan ini berjalan di
    // main thread eframe.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let Some(window) = view.window() else {
        return;
    };
    let Some(close) = window.standardWindowButton(NSWindowButton::CloseButton) else {
        return;
    };
    // SAFETY: tombol dan view induknya milik jendela yang masih hidup, dan
    // AppKit hanya dipakai dari callback main thread eframe.
    let Some(parent) = (unsafe { close.superview() }) else {
        return;
    };
    // SAFETY: sama seperti di atas.
    let Some(container) = (unsafe { parent.superview() }) else {
        return;
    };
    // Container membentang di bar paling atas jendela (origin AppKit ada di
    // bawah), dan induk tombol mengisinya.
    let mut rect = container.frame();
    rect.size.height = height;
    rect.origin.y = window.frame().size.height - height;
    if container.frame() != rect {
        container.setFrame(rect);
    }
    let edge = |kind| {
        window
            .standardWindowButton(kind)
            .map(|button| button.frame().origin.x)
    };
    let spacing = super::spacing(
        edge(NSWindowButton::CloseButton),
        edge(NSWindowButton::MiniaturizeButton),
    );
    let mut parent_rect = parent.frame();
    parent_rect.origin.y = 0.0;
    parent_rect.size.height = height;
    if parent.frame() != parent_rect {
        parent.setFrame(parent_rect);
    }
    for (index, kind) in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(button) = window.standardWindowButton(kind) {
            let size = button.frame().size;
            let (x, y) = super::button_origin(index, left, height, size.height, spacing);
            let mut origin = button.frame().origin;
            origin.x = x;
            origin.y = y;
            if button.frame().origin != origin {
                button.setFrameOrigin(origin);
            }
            if kind == NSWindowButton::ZoomButton {
                super::record_measured_width(x + size.width);
            }
        }
    }
}

/// Nomor jendela milik `frame`.
pub(super) fn window_number(frame: &eframe::Frame) -> Option<isize> {
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: eframe memberi NSView yang masih hidup, di main thread.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    Some(view.window()?.windowNumber())
}

thread_local! {
    /// Latar kaca jendela root, dibuat sekali saat kaca pertama kali dinyalakan.
    static GLASS_VIEW: std::cell::RefCell<Option<Retained<NSVisualEffectView>>> =
        const { std::cell::RefCell::new(None) };
}

/// Tampilkan (`on`) atau sembunyikan latar kaca di belakang isi jendela milik
/// `frame`, dengan material gelap (`dark`) atau terang. Tampilan diset
/// eksplisit: tema aplikasi bisa berbeda dari tampilan sistem. `false` bila
/// view efek tidak bisa dipasang (jendela belum ada).
pub(super) fn set_glass(frame: &eframe::Frame, on: bool, dark: bool) -> bool {
    GLASS_VIEW.with_borrow_mut(|slot| {
        if slot.is_none() && on {
            *slot = install_glass(frame);
        }
        match slot {
            Some(view) => {
                // SAFETY: nama tampilan adalah konstanta AppKit yang selalu ada.
                let name = unsafe {
                    if dark {
                        NSAppearanceNameDarkAqua
                    } else {
                        NSAppearanceNameAqua
                    }
                };
                view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
                view.setHidden(!on);
                true
            }
            None => !on,
        }
    })
}

/// Pasang `NSVisualEffectView` sebagai saudara content view di frame view
/// jendela, tepat di bawahnya. Bukan subview view winit: layer Metal wgpu
/// adalah sublayer view itu, jadi urutan gambar di dalamnya tidak terjamin.
fn install_glass(frame: &eframe::Frame) -> Option<Retained<NSVisualEffectView>> {
    let mtm = MainThreadMarker::new()?;
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: eframe memberi NSView yang masih hidup, di main thread.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let window = view.window()?;
    let content = window.contentView()?;
    // SAFETY: frame view milik jendela yang masih hidup, dipakai di main thread.
    let theme_frame = unsafe { content.superview() }?;

    let effect = NSVisualEffectView::new(mtm);
    effect.setFrame(theme_frame.bounds());
    effect.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    effect.setMaterial(NSVisualEffectMaterial::Sidebar);
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect.setState(NSVisualEffectState::FollowsWindowActiveState);
    theme_frame.addSubview_positioned_relativeTo(
        &effect,
        NSWindowOrderingMode::Below,
        Some(&content),
    );
    log::info!("[CHROME] Liquid Glass backdrop installed");
    Some(effect)
}

/// Setelan Accessibility > Display > Reduce transparency.
pub(super) fn reduce_transparency() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

/// Tampilan sistem saat ini (`AppleInterfaceStyle` = "Dark"), dibaca langsung
/// dari defaults: nilai egui basi selama tema jendela dipaksa.
pub(super) fn os_prefers_dark() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str("AppleInterfaceStyle"))
        .is_some_and(|s| s.to_string().eq_ignore_ascii_case("dark"))
}

/// `AppleActionOnDoubleClick` dan `AppleMiniaturizeOnDoubleClick` yang lama.
pub(super) fn double_click_defaults() -> (Option<String>, bool) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let action = defaults
        .stringForKey(&NSString::from_str("AppleActionOnDoubleClick"))
        .map(|action| action.to_string());
    let minimize = defaults.boolForKey(&NSString::from_str("AppleMiniaturizeOnDoubleClick"));
    (action, minimize)
}

/// Mouse-down kiri terakhir per jendela. Klik di header mengambilnya sekali;
/// jendela lalu ingat bahwa klik itu sudah dipakai sampai mouse-down berikutnya.
#[derive(Default)]
struct MouseDowns(HashMap<isize, Option<Retained<NSEvent>>>);

/// Hasil [`MouseDowns::take`] untuk satu jendela.
#[derive(Debug)]
enum Kept {
    /// Klik yang kini diambil.
    Press(Retained<NSEvent>),
    /// Sudah diambil pass egui atau strip lain.
    Taken,
    /// Belum ada mouse-down terlihat di jendela itu.
    Unknown,
}

impl MouseDowns {
    fn record(&mut self, event: &NSEvent) {
        use objc2::Message;

        self.0.insert(event.windowNumber(), Some(event.retain()));
    }

    fn take(&mut self, window: isize) -> Kept {
        match self.0.get_mut(&window) {
            Some(kept) => kept.take().map_or(Kept::Taken, Kept::Press),
            None => Kept::Unknown,
        }
    }
}

thread_local! {
    static MONITOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static MOUSE_DOWNS: std::cell::RefCell<MouseDowns> = std::cell::RefCell::default();
}

/// Pasang satu local monitor (sekali per aplikasi) yang menyimpan setiap
/// mouse-down kiri per jendela, untuk [`title_bar_press`].
pub(super) fn record_presses() {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventMask};

    // AppKit hanya boleh dipakai dari main thread (tes berjalan di thread lain).
    if MainThreadMarker::new().is_none() || MONITOR.replace(true) {
        return;
    }
    let block = RcBlock::new(|event: NonNull<NSEvent>| {
        // SAFETY: AppKit memberi local monitor event yang masih hidup.
        let event_ref = unsafe { event.as_ref() };
        MOUSE_DOWNS.with_borrow_mut(|downs| {
            // Lupakan klik di jendela yang sudah ditutup.
            if let Some(mtm) = MainThreadMarker::new() {
                let app = NSApplication::sharedApplication(mtm);
                downs
                    .0
                    .retain(|window, _| app.windowWithWindowNumber(*window).is_some());
            }
            downs.record(event_ref);
        });
        event.as_ptr()
    });
    // SAFETY: handler berjalan di main thread dan mengembalikan event yang
    // sama tanpa diubah; tidak pernah menelan input.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &block)
    };
    // Satu monitor seumur aplikasi; AppKit menyimpan handler-nya.
    std::mem::forget(monitor);
}

/// Tangani klik pada header di jendela `window` (nomor dari
/// `align_traffic_lights`); `down` = tombol masih ditekan. Mengembalikan
/// `true` bila pemanggil masih perlu mengirim `ViewportCommand::StartDrag`.
///
/// egui melihat klik setelah AppKit memprosesnya, saat `currentEvent` sering
/// sudah berupa event tekanan Force Touch; karena itu drag dimulai dari
/// mouse-down yang direkam. Klik kedua menjalankan setelan sistem.
pub(super) fn title_bar_press(window: Option<isize>, down: bool) -> bool {
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::{NSApplication, NSEventType};
    use objc2_foundation::NSObjectNSDelayedPerforming;

    let (event, kept) = match window {
        Some(window) => match MOUSE_DOWNS.with_borrow_mut(|downs| downs.take(window)) {
            Kept::Press(event) => (event, true),
            // Klik ini sudah dipakai pass lain: drag dari event berikutnya
            // bisa menyusul zoom, misalnya.
            Kept::Taken => return false,
            Kept::Unknown => return down,
        },
        // Viewport tanpa nomor jendela tidak bisa membedakan kliknya dari
        // jendela lain, jadi membaca event saat ini.
        None => {
            let Some(mtm) = MainThreadMarker::new() else {
                return down;
            };
            match NSApplication::sharedApplication(mtm).currentEvent() {
                Some(event) if event.r#type() == NSEventType::LeftMouseDown => (event, false),
                _ => return down,
            }
        }
    };
    let Some(window) = MainThreadMarker::new().and_then(|mtm| event.window(mtm)) else {
        return false;
    };
    if event.clickCount() != 2 {
        if !kept {
            return down;
        }
        if down {
            // AppKit butuh mouse-down itu sendiri; `StartDrag` akan memakai
            // event saat ini yang sering sudah event tekanan/drag.
            window.performWindowDragWithEvent(&event);
        }
        return false;
    }
    // Dijalankan dengan delay nol supaya egui menuntaskan frame ini dulu
    // sebelum AppKit mulai mengubah ukuran jendela.
    let (action, legacy) = double_click_defaults();
    // SAFETY: kedua selector NSWindow menerima satu argumen sender opsional.
    unsafe {
        match super::parse_double_click(action.as_deref(), legacy) {
            super::DoubleClick::Fill | super::DoubleClick::Nothing => {}
            super::DoubleClick::Minimize => {
                window.performSelector_withObject_afterDelay(sel!(performMiniaturize:), None, 0.0)
            }
            super::DoubleClick::Zoom => {
                window.performSelector_withObject_afterDelay(sel!(performZoom:), None, 0.0)
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::NSPoint;

    use super::{Kept, MOUSE_DOWNS, MouseDowns, title_bar_press};

    // Hanya nilai native; tidak pernah dikirim ke aplikasi.
    fn mouse_down(window: isize, clicks: isize, time: f64) -> Retained<NSEvent> {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDown,
            NSPoint::new(100., 10.),
            NSEventModifierFlags::empty(),
            time,
            window,
            None,
            1,
            clicks,
            0.,
        )
        .expect("mouse event")
    }

    #[test]
    fn a_window_takes_only_its_own_press_once() {
        let mut downs = MouseDowns::default();
        downs.record(&mouse_down(7, 2, 1.));
        downs.record(&mouse_down(8, 1, 2.));
        downs.record(&mouse_down(7, 1, 3.));
        assert!(matches!(downs.take(7), Kept::Press(e) if e.clickCount() == 1));
        assert!(matches!(downs.take(7), Kept::Taken));
        assert!(matches!(downs.take(9), Kept::Unknown));
        assert!(matches!(downs.take(8), Kept::Press(e) if e.clickCount() == 1));
    }

    #[test]
    fn a_kept_press_is_used_once() {
        MOUSE_DOWNS.with_borrow_mut(|d| d.record(&mouse_down(0, 2, 1.)));
        // Tanpa jendela nyata: tidak ada aksi, dan tidak ada drag.
        assert!(!title_bar_press(Some(0), true));
        // Pass kedua atas klik yang sama tidak memulai drag.
        assert!(!title_bar_press(Some(0), true));
        // Jendela tanpa mouse-down tercatat jatuh ke `StartDrag` selama ditekan.
        assert!(title_bar_press(Some(1), true));
        assert!(!title_bar_press(Some(1), false));
    }
}
