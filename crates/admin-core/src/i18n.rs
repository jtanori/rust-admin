//! Translation catalog and locale-aware formatting.
//!
//! Strings are looked up by key (`action.save`), never by English text, so the
//! same keys can be rendered from any locale. Missing keys fall back to the
//! English entry and, if that is missing too, to the key itself — a typo is
//! visible rather than silently blank.
//!
//! Number and date formatting follow the locale's real conventions (separators,
//! field order). This is not a full CLDR database; it covers the separators the
//! five shipped locales use and says so.

use serde::{Deserialize, Serialize};

use crate::calendar::CivilDate;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Locale {
    EnUs,
    DeDe,
    FrFr,
    EsEs,
    JaJp,
}

impl Locale {
    pub const ALL: [Locale; 5] = [
        Locale::EnUs,
        Locale::DeDe,
        Locale::FrFr,
        Locale::EsEs,
        Locale::JaJp,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::DeDe => "de-DE",
            Self::FrFr => "fr-FR",
            Self::EsEs => "es-ES",
            Self::JaJp => "ja-JP",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::EnUs => "English (US)",
            Self::DeDe => "Deutsch",
            Self::FrFr => "Français",
            Self::EsEs => "Español",
            Self::JaJp => "日本語",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|locale| locale.id() == id)
    }

    /// `(decimal separator, grouping separator, grouping size)`.
    fn number_style(self) -> (char, char, usize) {
        match self {
            Self::EnUs => ('.', ',', 3),
            Self::DeDe => (',', '.', 3),
            Self::FrFr => (',', '\u{202f}', 3), // narrow no-break space
            Self::EsEs => (',', '.', 3),
            Self::JaJp => ('.', ',', 3),
        }
    }

    pub fn format_number(self, value: f64, fraction_digits: usize) -> String {
        if !value.is_finite() {
            return value.to_string();
        }
        let (decimal, grouping, size) = self.number_style();
        let text = format!("{:.*}", fraction_digits, value.abs());
        let negative = value.is_sign_negative() && text.chars().any(|ch| ch != '0' && ch != '.');
        let (integer, fraction) = match text.split_once('.') {
            Some((integer, fraction)) => (integer.to_string(), Some(fraction.to_string())),
            None => (text, None),
        };

        let mut grouped = String::new();
        for (index, ch) in integer.chars().enumerate() {
            if index > 0 && (integer.len() - index) % size == 0 {
                grouped.push(grouping);
            }
            grouped.push(ch);
        }

        let mut out = String::new();
        if negative {
            out.push('-');
        }
        out.push_str(&grouped);
        if let Some(fraction) = fraction {
            out.push(decimal);
            out.push_str(&fraction);
        }
        out
    }

    /// Formats a date in the locale's field order. `2026-03-04` becomes
    /// `03/04/2026` (US), `04.03.2026` (DE), `04/03/2026` (FR/ES) or
    /// `2026/03/04` (JA).
    pub fn format_date(self, date: CivilDate) -> String {
        match self {
            Self::EnUs => format!("{:02}/{:02}/{:04}", date.month, date.day, date.year),
            Self::DeDe => format!("{:02}.{:02}.{:04}", date.day, date.month, date.year),
            Self::FrFr => format!("{:02}/{:02}/{:04}", date.day, date.month, date.year),
            Self::EsEs => format!("{:02}/{:02}/{:04}", date.day, date.month, date.year),
            Self::JaJp => format!("{:04}/{:02}/{:02}", date.year, date.month, date.day),
        }
    }
}

/// The key/value table for one locale.
pub fn catalog(locale: Locale) -> &'static [(&'static str, &'static str)] {
    match locale {
        Locale::EnUs => &[
            ("action.save", "Save"),
            ("action.cancel", "Cancel"),
            ("action.delete", "Delete"),
            ("action.create", "Create"),
            ("action.import", "Import"),
            ("action.export", "Export"),
            ("nav.dashboard", "Dashboard"),
            ("nav.settings", "Settings"),
            ("state.loading", "Loading"),
            ("state.empty", "No matching records"),
            ("state.error", "Something went wrong"),
            ("setup.database", "Database"),
            ("setup.admin", "Administrator"),
            ("setup.roles", "Roles"),
            ("setup.seed", "Seed data"),
        ],
        Locale::DeDe => &[
            ("action.save", "Speichern"),
            ("action.cancel", "Abbrechen"),
            ("action.delete", "Löschen"),
            ("action.create", "Erstellen"),
            ("action.import", "Importieren"),
            ("action.export", "Exportieren"),
            ("nav.dashboard", "Übersicht"),
            ("nav.settings", "Einstellungen"),
            ("state.loading", "Wird geladen"),
            ("state.empty", "Keine passenden Einträge"),
            ("state.error", "Etwas ist schiefgelaufen"),
            ("setup.database", "Datenbank"),
            ("setup.admin", "Administrator"),
            ("setup.roles", "Rollen"),
            ("setup.seed", "Beispieldaten"),
        ],
        Locale::FrFr => &[
            ("action.save", "Enregistrer"),
            ("action.cancel", "Annuler"),
            ("action.delete", "Supprimer"),
            ("action.create", "Créer"),
            ("action.import", "Importer"),
            ("action.export", "Exporter"),
            ("nav.dashboard", "Tableau de bord"),
            ("nav.settings", "Paramètres"),
            ("state.loading", "Chargement"),
            ("state.empty", "Aucun résultat"),
            ("state.error", "Une erreur est survenue"),
            ("setup.database", "Base de données"),
            ("setup.admin", "Administrateur"),
            ("setup.roles", "Rôles"),
            ("setup.seed", "Données d'exemple"),
        ],
        Locale::EsEs => &[
            ("action.save", "Guardar"),
            ("action.cancel", "Cancelar"),
            ("action.delete", "Eliminar"),
            ("action.create", "Crear"),
            ("action.import", "Importar"),
            ("action.export", "Exportar"),
            ("nav.dashboard", "Panel"),
            ("nav.settings", "Ajustes"),
            ("state.loading", "Cargando"),
            ("state.empty", "Sin resultados"),
            ("state.error", "Algo salió mal"),
            ("setup.database", "Base de datos"),
            ("setup.admin", "Administrador"),
            ("setup.roles", "Roles"),
            ("setup.seed", "Datos de ejemplo"),
        ],
        Locale::JaJp => &[
            ("action.save", "保存"),
            ("action.cancel", "キャンセル"),
            ("action.delete", "削除"),
            ("action.create", "作成"),
            ("action.import", "インポート"),
            ("action.export", "エクスポート"),
            ("nav.dashboard", "ダッシュボード"),
            ("nav.settings", "設定"),
            ("state.loading", "読み込み中"),
            ("state.empty", "一致するレコードがありません"),
            ("state.error", "問題が発生しました"),
            ("setup.database", "データベース"),
            ("setup.admin", "管理者"),
            ("setup.roles", "ロール"),
            ("setup.seed", "サンプルデータ"),
        ],
    }
}

/// Translates `key` for `locale`, falling back to English. `None` means the key
/// is absent from every catalog, which is a programming error, not a locale
/// problem.
pub fn translate(locale: Locale, key: &str) -> Option<&'static str> {
    catalog(locale)
        .iter()
        .chain(catalog(Locale::EnUs).iter())
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
}

/// Like [`translate`], but returns the key itself when it is missing, so a typo
/// shows up in the UI and in logs instead of rendering blank.
pub fn translate_owned(locale: Locale, key: &str) -> String {
    translate(locale, key)
        .map(str::to_string)
        .unwrap_or_else(|| key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_round_trip() {
        for locale in Locale::ALL {
            assert_eq!(Locale::from_id(locale.id()), Some(locale));
        }
        assert_eq!(Locale::from_id("xx-YY"), None);
    }

    #[test]
    fn every_locale_covers_the_english_keys() {
        let english: Vec<&str> = catalog(Locale::EnUs).iter().map(|(key, _)| *key).collect();
        for locale in Locale::ALL {
            let keys: Vec<&str> = catalog(locale).iter().map(|(key, _)| *key).collect();
            assert_eq!(keys, english, "{:?} key set drifted", locale);
        }
    }

    #[test]
    fn missing_keys_fall_back_to_english_then_the_key() {
        // All catalogs share keys, so simulate a miss with an absent key.
        assert_eq!(
            translate_owned(Locale::DeDe, "nope.nothing"),
            "nope.nothing"
        );
        assert_eq!(translate(Locale::DeDe, "action.save"), Some("Speichern"));
        assert_eq!(translate(Locale::EnUs, "action.save"), Some("Save"));
        assert_eq!(translate(Locale::EnUs, "nope.nothing"), None);
    }

    #[test]
    fn numbers_use_locale_separators() {
        assert_eq!(Locale::EnUs.format_number(1_284_500.5, 1), "1,284,500.5");
        assert_eq!(Locale::DeDe.format_number(1_284_500.5, 1), "1.284.500,5");
        assert_eq!(
            Locale::FrFr.format_number(1_284_500.5, 1),
            "1\u{202f}284\u{202f}500,5"
        );
        assert_eq!(Locale::EsEs.format_number(1_284_500.5, 1), "1.284.500,5");
        assert_eq!(Locale::JaJp.format_number(1_284_500.5, 1), "1,284,500.5");
    }

    #[test]
    fn numbers_keep_signs_and_rounding() {
        assert_eq!(Locale::EnUs.format_number(-1234.567, 2), "-1,234.57");
        assert_eq!(Locale::EnUs.format_number(0.0, 0), "0");
        assert_eq!(Locale::EnUs.format_number(-0.0, 0), "0");
        assert_eq!(Locale::EnUs.format_number(-0.001, 2), "0.00");
        assert_eq!(Locale::EnUs.format_number(999.0, 0), "999");
        assert_eq!(Locale::EnUs.format_number(1000.0, 0), "1,000");
        assert_eq!(Locale::EnUs.format_number(f64::NAN, 2), "NaN");
    }

    #[test]
    fn dates_use_locale_field_order() {
        let date = CivilDate::new(2026, 3, 4).unwrap();
        assert_eq!(Locale::EnUs.format_date(date), "03/04/2026");
        assert_eq!(Locale::DeDe.format_date(date), "04.03.2026");
        assert_eq!(Locale::FrFr.format_date(date), "04/03/2026");
        assert_eq!(Locale::EsEs.format_date(date), "04/03/2026");
        assert_eq!(Locale::JaJp.format_date(date), "2026/03/04");
    }
}
