//! Kode byte xterm untuk tombol dan paste. Memakai enum tombol sendiri
//! supaya bisa diuji tanpa `egui`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKey {
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
    Char(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }

    /// Parameter modifier xterm: 1 + shift + 2*alt + 4*ctrl.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }
}

const ESC: u8 = 0x1b;

fn csi(body: &str) -> Vec<u8> {
    let mut v = vec![ESC, b'['];
    v.extend_from_slice(body.as_bytes());
    v
}

fn ss3(c: u8) -> Vec<u8> {
    vec![ESC, b'O', c]
}

/// Tombol berbentuk `ESC [ <n> ~` (PageUp, Delete, F5+), dengan modifier `;m`.
fn tilde(n: u8, mods: Mods) -> Vec<u8> {
    if mods.any() {
        csi(&format!("{n};{}~", mods.param()))
    } else {
        csi(&format!("{n}~"))
    }
}

/// Tombol berbentuk `ESC [ X` (panah, Home, End) atau `ESC O X` di mode
/// kursor aplikasi; dengan modifier `ESC [ 1 ; m X`.
fn letter(c: u8, mods: Mods, app_cursor: bool) -> Vec<u8> {
    if mods.any() {
        csi(&format!("1;{}{}", mods.param(), c as char))
    } else if app_cursor {
        ss3(c)
    } else {
        csi(&(c as char).to_string())
    }
}

pub fn encode_key(key: TermKey, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let alt_prefix = |mut v: Vec<u8>| {
        if mods.alt {
            v.insert(0, ESC);
        }
        v
    };
    Some(match key {
        TermKey::Enter => alt_prefix(vec![b'\r']),
        TermKey::Backspace => {
            if mods.ctrl {
                alt_prefix(vec![0x08])
            } else {
                alt_prefix(vec![0x7f])
            }
        }
        TermKey::Tab => {
            if mods.shift {
                csi("Z")
            } else {
                alt_prefix(vec![b'\t'])
            }
        }
        TermKey::Escape => alt_prefix(vec![ESC]),
        TermKey::Up => letter(b'A', mods, app_cursor),
        TermKey::Down => letter(b'B', mods, app_cursor),
        TermKey::Right => letter(b'C', mods, app_cursor),
        TermKey::Left => letter(b'D', mods, app_cursor),
        TermKey::Home => letter(b'H', mods, app_cursor),
        TermKey::End => letter(b'F', mods, app_cursor),
        TermKey::PageUp => tilde(5, mods),
        TermKey::PageDown => tilde(6, mods),
        TermKey::Insert => tilde(2, mods),
        TermKey::Delete => tilde(3, mods),
        TermKey::F(n) => match n {
            1..=4 => {
                let c = b'P' + (n - 1);
                if mods.any() {
                    csi(&format!("1;{}{}", mods.param(), c as char))
                } else {
                    ss3(c)
                }
            }
            5 => tilde(15, mods),
            6..=8 => tilde(17 + (n - 6), mods),
            9 | 10 => tilde(20 + (n - 9), mods),
            11 | 12 => tilde(23 + (n - 11), mods),
            _ => return None,
        },
        TermKey::Char(c) => {
            if mods.ctrl {
                let b = match c {
                    'a'..='z' => c as u8 - b'a' + 1,
                    'A'..='Z' => c as u8 - b'A' + 1,
                    ' ' | '@' | '2' => 0x00,
                    '[' | '3' => ESC,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '-' | '7' => 0x1f,
                    '?' | '8' => 0x7f,
                    _ => return None,
                };
                alt_prefix(vec![b])
            } else {
                let mut buf = [0u8; 4];
                alt_prefix(c.encode_utf8(&mut buf).as_bytes().to_vec())
            }
        }
    })
}

/// Penanda akhir bracketed paste.
const PASTE_END: &str = "\x1b[201~";

pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // Semua karakter kontrol (C0, DEL, C1 termasuk CSI U+009B) dibuang
    // kecuali tab dan baris baru: tanpa ESC, teks tempelan tidak bisa
    // menutup mode bracketed atau menyisipkan escape sequence lain.
    let clean: String = text
        .chars()
        .filter(|&c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    if bracketed {
        let mut v = b"\x1b[200~".to_vec();
        v.extend_from_slice(clean.as_bytes());
        v.extend_from_slice(PASTE_END.as_bytes());
        v
    } else {
        clean.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };
    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };

    fn k(key: TermKey, mods: Mods, app: bool) -> Vec<u8> {
        encode_key(key, mods, app).expect("encodable")
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        assert_eq!(k(TermKey::Up, NONE, false), b"\x1b[A");
        assert_eq!(k(TermKey::Left, NONE, false), b"\x1b[D");
        assert_eq!(k(TermKey::Up, NONE, true), b"\x1bOA");
        assert_eq!(k(TermKey::Right, NONE, true), b"\x1bOC");
        assert_eq!(k(TermKey::Home, NONE, false), b"\x1b[H");
        assert_eq!(k(TermKey::End, NONE, false), b"\x1b[F");
        assert_eq!(k(TermKey::Enter, NONE, false), b"\r");
        assert_eq!(k(TermKey::Backspace, NONE, false), [0x7f]);
        assert_eq!(k(TermKey::Tab, NONE, false), b"\t");
        assert_eq!(
            k(
                TermKey::Tab,
                Mods {
                    shift: true,
                    ..NONE
                },
                false
            ),
            b"\x1b[Z"
        );
    }

    #[test]
    fn ctrl_letters_become_control_bytes() {
        assert_eq!(k(TermKey::Char('c'), CTRL, false), [0x03]);
        assert_eq!(k(TermKey::Char('w'), CTRL, false), [0x17]);
        assert_eq!(k(TermKey::Char('C'), CTRL, false), [0x03]);
        assert_eq!(k(TermKey::Char(' '), CTRL, false), [0x00]);
        assert_eq!(k(TermKey::Char('['), CTRL, false), [0x1b]);
        assert_eq!(
            k(TermKey::Char('b'), Mods { alt: true, ..NONE }, false),
            b"\x1bb"
        );
        assert_eq!(k(TermKey::Char('é'), NONE, false), "é".as_bytes());
    }

    #[test]
    fn modified_arrows() {
        assert_eq!(k(TermKey::Left, CTRL, false), b"\x1b[1;5D");
        assert_eq!(k(TermKey::Left, CTRL, true), b"\x1b[1;5D");
        assert_eq!(
            k(
                TermKey::Up,
                Mods {
                    shift: true,
                    ..NONE
                },
                false
            ),
            b"\x1b[1;2A"
        );
        assert_eq!(k(TermKey::Delete, CTRL, false), b"\x1b[3;5~");
    }

    #[test]
    fn function_keys() {
        assert_eq!(k(TermKey::F(1), NONE, false), b"\x1bOP");
        assert_eq!(k(TermKey::F(4), NONE, false), b"\x1bOS");
        assert_eq!(k(TermKey::F(5), NONE, false), b"\x1b[15~");
        assert_eq!(k(TermKey::F(6), NONE, false), b"\x1b[17~");
        assert_eq!(k(TermKey::F(8), NONE, false), b"\x1b[19~");
        assert_eq!(k(TermKey::F(9), NONE, false), b"\x1b[20~");
        assert_eq!(k(TermKey::F(10), NONE, false), b"\x1b[21~");
        assert_eq!(k(TermKey::F(11), NONE, false), b"\x1b[23~");
        assert_eq!(k(TermKey::F(12), NONE, false), b"\x1b[24~");
        assert_eq!(encode_key(TermKey::F(13), NONE, false), None);
        assert_eq!(k(TermKey::PageUp, NONE, false), b"\x1b[5~");
        assert_eq!(k(TermKey::PageDown, NONE, false), b"\x1b[6~");
        assert_eq!(k(TermKey::Insert, NONE, false), b"\x1b[2~");
        assert_eq!(k(TermKey::Delete, NONE, false), b"\x1b[3~");
    }

    #[test]
    fn paste_respects_bracketed_mode() {
        assert_eq!(encode_paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
        // Teks yang mencoba menutup mode bracketed tidak bisa lolos.
        assert_eq!(
            encode_paste("x\x1b[201~rm -rf /\n", true),
            b"\x1b[200~x[201~rm -rf /\n\x1b[201~"
        );
        // Penanda akhir bertumpuk tidak menyatu kembali setelah dibersihkan.
        let nested = encode_paste("\x1b[20\x1b[201~1~id\n", true);
        let inner = &nested[6..nested.len() - 6];
        assert!(!inner.contains(&0x1b), "{inner:?}");
        assert_eq!(inner, b"[20[201~1~id\n");
        // CSI 8-bit (U+009B) dan kontrol lain juga dibuang; tab tetap.
        assert_eq!(
            encode_paste("a\u{9b}201~\x07\tb", false),
            "a201~\tb".as_bytes()
        );
    }
}
