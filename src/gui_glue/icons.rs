//! Ikon UI untuk tipe model headless. `egui_icons` bergantung pada egui, jadi
//! pemetaan ikon tinggal di sisi GUI sebagai trait ekstensi.

use crate::models::enums::DatabaseType;

/// Ikon glyph (`egui_icons`) untuk sebuah [`DatabaseType`].
pub trait DatabaseTypeIcon {
    /// Ikon dari egui_icons untuk tipe database ini
    fn icon(&self) -> &'static str;
}

impl DatabaseTypeIcon for DatabaseType {
    fn icon(&self) -> &'static str {
        match self {
            DatabaseType::MySQL => egui_icons::icons::ICON_DOLPHIN.codepoint,
            DatabaseType::PostgreSQL => egui_icons::icons::ICON_ELEPHANT.codepoint,
            DatabaseType::SQLite => egui_icons::icons::ICON_FILE_DOCUMENT_OUTLINE.codepoint,
            DatabaseType::Redis => egui_icons::icons::ICON_MEMORY.codepoint,
            DatabaseType::MsSQL => egui_icons::icons::ICON_STORAGE.codepoint,
            DatabaseType::MongoDB => egui_icons::icons::ICON_LEAF.codepoint,
            DatabaseType::ApiHttp => egui_icons::icons::ICON_PUBLIC.codepoint,
            DatabaseType::Plugin(_) => egui_icons::icons::ICON_EXTENSION.codepoint,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_type_icons_are_icon_font() {
        let all = [
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::SQLite,
            DatabaseType::Redis,
            DatabaseType::MsSQL,
            DatabaseType::MongoDB,
            DatabaseType::ApiHttp,
            DatabaseType::Plugin("any".to_string()),
        ];
        for db in all {
            let icon = db.icon();
            assert_eq!(icon.chars().count(), 1, "{db:?}");
            let c = icon.chars().next().unwrap_or(' ') as u32;
            assert!(
                matches!(c, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD),
                "{db:?} memakai {icon:?}, bukan ikon font"
            );
        }
    }
}
