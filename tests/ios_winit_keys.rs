//! Menjalankan unit test tabel tombol iOS dari patch winit di semua platform.
//! Modulnya sendiri hanya dikompilasi untuk iOS, jadi disertakan lewat `#[path]`.
#![cfg(not(target_os = "android"))]

mod keyboard {
    pub use winit::keyboard::*;
}

#[path = "../patches/winit/src/platform_impl/ios/hid.rs"]
mod hid;

#[test]
fn paste_shortcut_usage_is_the_v_key() {
    assert_eq!(
        hid::text_key_code(hid::USAGE_V),
        Some(keyboard::KeyCode::KeyV)
    );
}
