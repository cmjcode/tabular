//! Integrasi iOS/iPadOS: menerima `tabular://` (termasuk dari aksi Shortcuts "Open
//! URL") dan Handoff dari Mac (M1, M5), clipboard sistem, tinggi keyboard layar,
//! dan siklus hidup aplikasi (latar belakang, peringatan memori).
//!
//! `UIApplicationDelegate` dimiliki winit, jadi method delegate yang dibutuhkan
//! ditambahkan ke kelasnya saat runtime. [`install_url_receivers`] dipanggil
//! dari closure pembuatan aplikasi eframe, yang di iOS berjalan di dalam
//! `didFinishLaunching`, sehingga URL yang meluncurkan aplikasi tetap diterima.

use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use eframe::egui;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::{CGRect, NSString, run_on_main};

use crate::touch_input::{self, KeyRepeater};

const HANDOFF_ACTIVITY_TYPE: &str = "id.tabular.database.query";

unsafe fn ns_to_string(obj: *mut AnyObject) -> Option<String> {
    let s = obj as *const NSString;
    unsafe { s.as_ref() }.map(|s| s.to_string())
}

extern "C" fn open_url(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    url: *mut AnyObject,
    _options: *mut AnyObject,
) -> Bool {
    if url.is_null() {
        return Bool::NO;
    }
    let text = unsafe {
        let s: *mut AnyObject = msg_send![url, absoluteString];
        ns_to_string(s)
    };
    match text {
        Some(t) if t.to_ascii_lowercase().starts_with("tabular:") => {
            crate::deeplink::push_incoming(t);
            Bool::YES
        }
        _ => Bool::NO,
    }
}

extern "C" fn continue_user_activity(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    activity: *mut AnyObject,
    _restoration: *mut AnyObject,
) -> Bool {
    if activity.is_null() {
        return Bool::NO;
    }
    unsafe {
        let kind: *mut AnyObject = msg_send![activity, activityType];
        if ns_to_string(kind).as_deref() != Some(HANDOFF_ACTIVITY_TYPE) {
            return Bool::NO;
        }
        let info: *mut AnyObject = msg_send![activity, userInfo];
        if info.is_null() {
            return Bool::NO;
        }
        let key = NSString::from_str("url");
        let value: *mut AnyObject = msg_send![info, objectForKey: &*key];
        let Some(url) = ns_to_string(value) else {
            return Bool::NO;
        };
        crate::deeplink::push_incoming(url);
    }
    Bool::YES
}

unsafe fn add_method(cls: &AnyClass, sel: Sel, imp: objc2::runtime::Imp, types: &CStr) {
    if cls.responds_to(sel) {
        return;
    }
    let added = unsafe {
        objc2::ffi::class_addMethod(
            cls as *const AnyClass as *mut objc2::ffi::objc_class,
            sel.as_ptr(),
            Some(imp),
            types.as_ptr(),
        )
    };
    if added == objc2::ffi::NO {
        log::warn!("[DEEPLINK] could not add {sel:?} to the app delegate");
    }
}

type DelegateImp =
    extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject) -> Bool;

/// Tambahkan handler URL dan Handoff ke delegate aplikasi (milik winit).
fn install_url_receivers() {
    unsafe {
        let Some(app_cls) = AnyClass::get("UIApplication") else {
            return;
        };
        let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
        if app.is_null() {
            return;
        }
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(delegate) = delegate.as_ref() else {
            log::debug!("[DEEPLINK] no UIApplication delegate yet");
            return;
        };
        let cls = delegate.class();
        add_method(
            cls,
            sel!(application:openURL:options:),
            std::mem::transmute::<DelegateImp, objc2::runtime::Imp>(open_url),
            c"B@:@@@",
        );
        add_method(
            cls,
            sel!(application:continueUserActivity:restorationHandler:),
            std::mem::transmute::<DelegateImp, objc2::runtime::Imp>(continue_user_activity),
            c"B@:@@@?",
        );
    }
}

// ----------------- Clipboard -----------------

/// Teks clipboard sistem. Hanya dipanggil saat pengguna menempel: iPadOS menampilkan
/// banner izin setiap kali clipboard dari aplikasi lain dibaca.
pub fn clipboard_text() -> Option<String> {
    unsafe {
        let board: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
        if board.is_null() {
            return None;
        }
        let text: *mut AnyObject = msg_send![board, string];
        ns_to_string(text)
    }
}

pub fn set_clipboard_text(text: &str) {
    let value = NSString::from_str(text);
    unsafe {
        let board: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
        if !board.is_null() {
            let _: () = msg_send![board, setString: &*value];
        }
    }
}

// ----------------- Notifikasi UIKit -----------------

static REPAINT: OnceLock<egui::Context> = OnceLock::new();
/// Frame keyboard layar terakhir, koordinat layar (pt UIKit).
static KEYBOARD_FRAME: Mutex<Option<egui::Rect>> = Mutex::new(None);
static FLUSH_SESSION: AtomicBool = AtomicBool::new(false);
static MEMORY_WARNING: AtomicBool = AtomicBool::new(false);
static BACKGROUND_TASK: AtomicUsize = AtomicUsize::new(0);

fn wake() {
    if let Some(ctx) = REPAINT.get() {
        ctx.request_repaint();
    }
}

fn to_rect(r: CGRect) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(r.origin.x as f32, r.origin.y as f32),
        egui::vec2(r.size.width as f32, r.size.height as f32),
    )
}

extern "C" fn keyboard_frame_changed(_this: *mut AnyObject, _cmd: Sel, note: *mut AnyObject) {
    let frame = unsafe {
        let info: *mut AnyObject = msg_send![note, userInfo];
        if info.is_null() {
            return;
        }
        let key = NSString::from_str("UIKeyboardFrameEndUserInfoKey");
        let value: *mut AnyObject = msg_send![info, objectForKey: &*key];
        if value.is_null() {
            return;
        }
        let rect: CGRect = msg_send![value, CGRectValue];
        to_rect(rect)
    };
    *KEYBOARD_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
    wake();
}

extern "C" fn keyboard_hidden(_this: *mut AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    *KEYBOARD_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = None;
    wake();
}

/// Aplikasi akan masuk latar belakang: iPadOS boleh mematikannya kapan saja setelah ini,
/// jadi sesi harus sudah ada di disk.
extern "C" fn will_resign_active(_this: *mut AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    FLUSH_SESSION.store(true, Ordering::Release);
    unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        let none: *mut AnyObject = std::ptr::null_mut();
        // Minta waktu tambahan supaya frame penyimpan sempat berjalan.
        let task: usize = msg_send![
            app,
            beginBackgroundTaskWithName: none,
            expirationHandler: NilBlock(std::ptr::null())
        ];
        end_background_task(BACKGROUND_TASK.swap(task, Ordering::AcqRel));
    }
    wake();
    // Jaring pengaman: task yang tidak diakhiri membuat iPadOS mematikan aplikasi.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        end_background_task(BACKGROUND_TASK.swap(0, Ordering::AcqRel));
    });
}

/// Argumen blok kosong; objc2 memeriksa encoding argumen di build debug.
#[repr(transparent)]
struct NilBlock(*const std::ffi::c_void);

// SAFETY: blok Objective-C adalah satu pointer, dan di sini selalu `nil`.
unsafe impl objc2::Encode for NilBlock {
    const ENCODING: objc2::Encoding = objc2::Encoding::Block;
}

fn end_background_task(task: usize) {
    // 0 = UIBackgroundTaskInvalid.
    if task == 0 {
        return;
    }
    run_on_main(move |_| unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        let _: () = msg_send![app, endBackgroundTask: task];
    });
}

/// Socket bisa sudah diputus selama aplikasi ditangguhkan; tunnel yang mati dibuka ulang.
extern "C" fn will_enter_foreground(_this: *mut AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    crate::ssh_tunnel::probe_after_resume();
    wake();
}

extern "C" fn memory_warning(_this: *mut AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    MEMORY_WARNING.store(true, Ordering::Release);
    wake();
}

/// Sesi perlu disimpan sekarang juga (sekali per masuk latar belakang).
pub fn take_flush_request() -> bool {
    FLUSH_SESSION.swap(false, Ordering::AcqRel)
}

/// Dipanggil setelah sesi tertulis ke disk.
pub fn flush_finished() {
    end_background_task(BACKGROUND_TASK.swap(0, Ordering::AcqRel));
}

pub fn take_memory_warning() -> bool {
    MEMORY_WARNING.swap(false, Ordering::AcqRel)
}

/// Pulihkan akses folder pilihan pengguna sebelum data dir dibaca (data dir bisa berada
/// di folder itu). Provider yang lambat (iCloud) tidak boleh menahan peluncuran.
pub fn restore_folder_access() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        crate::platform_ios_dialogs::restore_folder_access();
        let _ = tx.send(());
    });
    if rx.recv_timeout(Duration::from_secs(2)).is_err() {
        log::warn!("[IOS] folder access is still being restored");
    }
}

type NoteImp = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject);

/// Pasang pengamat notifikasi dan plugin input egui. Dipanggil sekali dari closure
/// pembuatan aplikasi (main thread).
pub fn install(ctx: &egui::Context) {
    if REPAINT.set(ctx.clone()).is_err() {
        return;
    }
    install_url_receivers();
    ctx.add_plugin(IosInput::default());
    // Menggulir dengan jari tidak boleh menutup keyboard; hanya ketukan di tempat lain.
    ctx.options_mut(|o| {
        o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Clicks;
    });

    let handlers: [(Sel, NoteImp, &str); 5] = [
        (
            sel!(tabularKeyboardFrameChanged:),
            keyboard_frame_changed,
            "UIKeyboardWillChangeFrameNotification",
        ),
        (
            sel!(tabularKeyboardHidden:),
            keyboard_hidden,
            "UIKeyboardWillHideNotification",
        ),
        (
            sel!(tabularWillResignActive:),
            will_resign_active,
            "UIApplicationWillResignActiveNotification",
        ),
        (
            sel!(tabularWillEnterForeground:),
            will_enter_foreground,
            "UIApplicationWillEnterForegroundNotification",
        ),
        (
            sel!(tabularMemoryWarning:),
            memory_warning,
            "UIApplicationDidReceiveMemoryWarningNotification",
        ),
    ];
    unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(delegate) = delegate.as_ref() else {
            log::warn!("[IOS] no UIApplication delegate; keyboard and lifecycle events are off");
            return;
        };
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        for (selector, imp, name) in handlers {
            add_method(
                delegate.class(),
                selector,
                std::mem::transmute::<NoteImp, objc2::runtime::Imp>(imp),
                c"v@:@",
            );
            let name = NSString::from_str(name);
            let any: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![
                center,
                addObserver: delegate,
                selector: selector,
                name: &*name,
                object: any
            ];
        }
    }
}

/// Jendela aplikasi dalam koordinat layar, dan tepi bawah layar.
fn window_on_screen() -> Option<(egui::Rect, f32)> {
    unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        let windows: *mut AnyObject = msg_send![app, windows];
        let window: *mut AnyObject = msg_send![windows, firstObject];
        if window.is_null() {
            return None;
        }
        let screen: *mut AnyObject = msg_send![window, screen];
        let space: *mut AnyObject = msg_send![screen, coordinateSpace];
        let bounds: CGRect = msg_send![window, bounds];
        let on_screen: CGRect = msg_send![window, convertRect: bounds, toCoordinateSpace: space];
        let screen_bounds: CGRect = msg_send![screen, bounds];
        Some((to_rect(on_screen), to_rect(screen_bounds).bottom()))
    }
}

fn keyboard_height() -> f32 {
    let frame = *KEYBOARD_FRAME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(frame) = frame else { return 0.0 };
    window_on_screen().map_or(0.0, |(window, bottom)| {
        touch_input::keyboard_overlap(frame, window, bottom)
    })
}

/// Menyambungkan hal yang tidak dilakukan egui-winit di iOS.
#[derive(Default)]
struct IosInput {
    repeater: KeyRepeater,
    safe_area: egui::epaint::MarginF32,
    paste_requested: bool,
    command_held: bool,
}

impl egui::Plugin for IosInput {
    fn debug_name(&self) -> &'static str {
        "tabular_ios_input"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // egui-winit hanya mengirim safe area saat berubah; simpan nilai dasarnya lalu
        // tambahkan keyboard. Keduanya dalam pt UIKit, sedangkan egui memakai zoom-nya.
        if let Some(insets) = input.safe_area_insets {
            self.safe_area = insets.0;
        }
        let zoom = ctx.zoom_factor().max(0.1);
        let keyboard = keyboard_height();
        let base = self.safe_area;
        input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left: base.left / zoom,
            right: base.right / zoom,
            top: base.top / zoom,
            bottom: base.bottom.max(keyboard) / zoom,
        }));
        touch_input::set_keyboard_visible(ctx, keyboard > 0.0);

        // Pelepasan Cmd dan hurufnya bisa jatuh di frame yang sama.
        let command = winit::platform::ios::command_key_held();
        touch_input::fix_modifiers(&mut input.events, command || self.command_held);
        self.command_held = command;

        if winit::platform::ios::take_keyboard_dismissed() {
            ctx.memory_mut(|m| m.stop_text_input());
        }

        if winit::platform::ios::take_paste_shortcut() {
            // egui-winit mungkin menempel teks lama dari clipboard internalnya.
            input.events.retain(|e| !matches!(e, egui::Event::Paste(_)));
            self.paste_requested = true;
        }
        if std::mem::take(&mut self.paste_requested)
            && let Some(text) = clipboard_text().filter(|t| !t.is_empty())
        {
            let text = text.replace("\r\n", "\n");
            input.events.push(egui::Event::Paste(text));
        }

        if !input.focused {
            self.repeater.clear();
        }
        let now = input.time.unwrap_or_else(|| ctx.input(|i| i.time));
        if let Some(wait) = self.repeater.process(now, &mut input.events) {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                set_clipboard_text(text);
            }
        }
        for viewport in output.viewport_output.values_mut() {
            viewport.commands.retain(|command| {
                let paste = matches!(command, egui::ViewportCommand::RequestPaste);
                if paste {
                    self.paste_requested = true;
                    ctx.request_repaint();
                }
                !paste
            });
        }
    }
}
