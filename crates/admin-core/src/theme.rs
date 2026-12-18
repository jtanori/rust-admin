//! Theme tokens.
//!
//! A theme is data, not a stylesheet rewrite: presets carry the accent and
//! surface colours, and [`Theme::css_variables`] renders them as CSS custom
//! properties. Applying the result to a root element makes every component that
//! reads `var(--ra-*)` follow the theme.
//!
//! A theme carries an accent family, a surface preset (shadcn/ui is the
//! permanent default; Material is an optional cosmetic preset expressed as
//! plain data — no JS runtime dependency), a radius and a font scale.
//! [`ThemeMode`] describes how dark is resolved (light / dark / system).
//!
//! Scope note: this repository's primitives still use literal Tailwind colours
//! in places. The tokens are real, the migration is partial, and the audit says
//! so instead of claiming a complete theme engine.

use serde::{Deserialize, Serialize};

/// Accent presets. Each carries a foreground colour that keeps text readable on
/// the accent, chosen for contrast rather than guessed per component.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Indigo,
    Emerald,
    Violet,
    Amber,
    Rose,
}

impl Accent {
    pub const ALL: [Accent; 5] = [
        Accent::Indigo,
        Accent::Emerald,
        Accent::Violet,
        Accent::Amber,
        Accent::Rose,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Indigo => "indigo",
            Self::Emerald => "emerald",
            Self::Violet => "violet",
            Self::Amber => "amber",
            Self::Rose => "rose",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Indigo => "Indigo",
            Self::Emerald => "Emerald",
            Self::Violet => "Violet",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
        }
    }

    /// `(accent, hover, foreground)` hex values.
    pub fn palette(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Indigo => ("#4f46e5", "#4338ca", "#ffffff"),
            Self::Emerald => ("#059669", "#047857", "#ffffff"),
            Self::Violet => ("#7c3aed", "#6d28d9", "#ffffff"),
            Self::Amber => ("#d97706", "#b45309", "#1c1917"),
            Self::Rose => ("#e11d48", "#be123c", "#ffffff"),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|accent| accent.id() == id)
    }
}

/// How dark mode is resolved for the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    /// Always light.
    Light,
    /// Always dark.
    Dark,
    /// Follow the OS preference (`prefers-color-scheme`), live.
    #[default]
    System,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System];

    pub fn id(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::System => "System",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

/// The six surface tokens of a preset, as `r g b` triplets ready for
/// `rgb(var(--ra-…) / <alpha-value>)` in the host Tailwind config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfacePalette {
    pub surface: &'static str,
    pub panel: &'static str,
    pub muted: &'static str,
    pub line: &'static str,
    pub ink: &'static str,
    pub subtle: &'static str,
}

impl SurfacePalette {
    fn pairs(&self) -> [(&'static str, &'static str); 6] {
        [
            ("--ra-surface", self.surface),
            ("--ra-panel", self.panel),
            ("--ra-muted", self.muted),
            ("--ra-line", self.line),
            ("--ra-ink", self.ink),
            ("--ra-subtle", self.subtle),
        ]
    }
}

/// Surface presets. shadcn/ui (zinc) is the permanent default and matches the
/// values already shipped in `input.css`; Material is an optional cosmetic
/// preset carried as data only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfacePreset {
    #[default]
    Shadcn,
    Material,
}

impl SurfacePreset {
    pub const ALL: [SurfacePreset; 2] = [SurfacePreset::Shadcn, SurfacePreset::Material];

    pub fn id(self) -> &'static str {
        match self {
            Self::Shadcn => "shadcn",
            Self::Material => "material",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Shadcn => "shadcn/ui",
            Self::Material => "Material",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.id() == id)
    }

    /// The light-mode surface tokens for this preset.
    pub fn light_palette(self) -> SurfacePalette {
        match self {
            // Matches the shipped `:root` block (zinc-50/white/zinc-100/
            // zinc-200/zinc-900/zinc-500) so the default preset changes nothing.
            Self::Shadcn => SurfacePalette {
                surface: "250 250 250",
                panel: "255 255 255",
                muted: "244 244 245",
                line: "228 228 231",
                ink: "24 24 27",
                subtle: "113 113 122",
            },
            // Material 3 baseline approximations: surface, surface-container,
            // outline-variant, on-surface, on-surface-variant.
            Self::Material => SurfacePalette {
                surface: "254 247 255",
                panel: "255 255 255",
                muted: "236 230 240",
                line: "202 196 208",
                ink: "29 27 32",
                subtle: "73 69 78",
            },
        }
    }

    /// The dark-mode surface tokens for this preset.
    pub fn dark_palette(self) -> SurfacePalette {
        match self {
            // Matches the shipped `.dark` block (zinc-950/zinc-900/zinc-800/
            // zinc-800/zinc-50/zinc-400); muted shares zinc-800 with line,
            // exactly as the current secondary/ghost button shades do.
            Self::Shadcn => SurfacePalette {
                surface: "9 9 11",
                panel: "24 24 27",
                muted: "39 39 42",
                line: "39 39 42",
                ink: "250 250 250",
                subtle: "161 161 170",
            },
            Self::Material => SurfacePalette {
                surface: "20 18 24",
                panel: "29 27 32",
                muted: "33 31 38",
                line: "73 69 78",
                ink: "230 224 233",
                subtle: "202 196 208",
            },
        }
    }
}

/// The configurable surface of the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub accent: Accent,
    /// Corner radius in pixels; clamped to 0-24 by [`Theme::sanitised`].
    pub radius_px: u8,
    /// Base font size percentage; clamped to 80-125.
    pub font_scale_pct: u8,
    /// Surface token preset; shadcn/ui is the permanent default.
    #[serde(default)]
    pub preset: SurfacePreset,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Accent::Indigo,
            radius_px: 8,
            font_scale_pct: 100,
            preset: SurfacePreset::Shadcn,
        }
    }
}

impl Theme {
    pub const MIN_RADIUS: u8 = 0;
    pub const MAX_RADIUS: u8 = 24;
    pub const MIN_FONT_SCALE: u8 = 80;
    pub const MAX_FONT_SCALE: u8 = 125;

    /// Clamps user input so a wild configurator value cannot break the layout.
    pub fn sanitised(mut self) -> Self {
        self.radius_px = self.radius_px.clamp(Self::MIN_RADIUS, Self::MAX_RADIUS);
        self.font_scale_pct = self
            .font_scale_pct
            .clamp(Self::MIN_FONT_SCALE, Self::MAX_FONT_SCALE);
        self
    }

    /// CSS declarations for a root element. Deterministic ordering makes the
    /// output easy to diff and to test. `dark` selects which surface palette
    /// is emitted, because inline custom properties on `<html>` outrank the
    /// stylesheet's `.dark` rule.
    ///
    /// Signature change in the theme migration: `dark` was added when
    /// surfaces became first-class. Pre-migration `css_variables()` calls
    /// render the light palette (`css_variables(false)`); callers inside a
    /// dark document should pass the resolved state or go through
    /// `admin_ui::theme::apply_preferences`.
    pub fn css_variables(&self, dark: bool) -> String {
        self.variable_pairs(dark)
            .iter()
            .map(|(name, value)| format!("{name}: {value};\n"))
            .collect()
    }

    /// The same declarations as `(property, value)` pairs, for callers that
    /// set each custom property on a DOM element style (`set_property`) instead
    /// of injecting a stylesheet. Includes the surface tokens for `dark`, so
    /// one write covers accent, radius, font scale and surfaces together.
    ///
    /// Standalone consumers (build-time CSS generation) must resolve the
    /// host's mode themselves and regenerate on every mode change: the
    /// inline pairs outrank the stylesheet's `.dark` rule, so a fixed
    /// mode's output will not follow a later flip. Browser integrations
    /// should call `apply_preferences` instead — it owns that decision.
    pub fn variable_pairs(&self, dark: bool) -> Vec<(&'static str, String)> {
        let sanitised = self.sanitised();
        let (accent, accent_hover, accent_fg) = sanitised.accent.palette();
        let palette = if dark {
            sanitised.preset.dark_palette()
        } else {
            sanitised.preset.light_palette()
        };
        let mut pairs = vec![
            ("--ra-accent", accent.to_string()),
            ("--ra-accent-hover", accent_hover.to_string()),
            ("--ra-accent-fg", accent_fg.to_string()),
            ("--ra-radius", format!("{}px", sanitised.radius_px)),
            ("--ra-font-scale", format!("{}%", sanitised.font_scale_pct)),
        ];
        pairs.extend(
            palette
                .pairs()
                .into_iter()
                .map(|(name, value)| (name, value.to_string())),
        );
        pairs
    }
}

/// Portable JSON snapshot of the theme controls: what the configurator's
/// Export button writes and its Import button parses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeExport {
    pub accent: String,
    /// Any integer token on the wire — even `2^127` and beyond — is
    /// validated and clamped before narrowing, so it reaches
    /// [`ThemeExport::to_theme`] instead of failing deserialisation;
    /// fractional values stay rejected.
    #[serde(deserialize_with = "clamp_imported_int")]
    pub radius_px: i128,
    #[serde(deserialize_with = "clamp_imported_int")]
    pub font_scale_pct: i128,
    pub preset: String,
    pub mode: String,
}

/// Reads an imported integer token without narrowing first: numbers that
/// fit `i128` are taken as-is, larger integral values saturate to the
/// `i128` bounds (the clamp in [`ThemeExport::to_theme`] then applies the
/// real limits), and fractional values are rejected.
fn clamp_imported_int<'de, D>(deserializer: D) -> Result<i128, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let value = serde_json::Value::deserialize(deserializer)?;
    let serde_json::Value::Number(number) = value else {
        return Err(D::Error::custom("expected an integer"));
    };
    // The raw token survives (`arbitrary_precision`): honour it instead of
    // a rounded f64 — `8.0` is 8, `8.0000000000000001` is not an integer
    // even though it rounds to one, and oversized integers saturate so the
    // real clamp in `to_theme` applies.
    exact_integer_token(number.as_str()).ok_or_else(|| D::Error::custom("expected an integer"))
}

/// The token's exact value when (and only when) it denotes an integer.
/// Significand and exponent are handled together: `8`, `8.0` and `0.8e1`
/// are all 8, while `8.0000000000000001` and `80000000000000001e-16`
/// are not integers even though an `f64` rounds them to one. Oversized
/// integers saturate so `to_theme`'s clamp applies.
fn exact_integer_token(raw: &str) -> Option<i128> {
    let (negative, rest) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let (mantissa, exponent_token) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (rest, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (mantissa, ""),
    };
    if whole.is_empty()
        || !whole.chars().all(|c| c.is_ascii_digit())
        || !fraction.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let mut digits = format!("{whole}{fraction}");
    // An all-zero significand is zero whatever the exponent says —
    // `0e-1` is 0, and `0e9223372036854775808` is too. Checked before
    // the exponent is narrowed, so an out-of-range magnitude cannot
    // reject it.
    if digits.chars().all(|c| c == '0') {
        return Some(0);
    }
    // Exponent digits are validated (and saturated) before any
    // narrowing: `1e9223372036854775808` has no i64 representation but
    // must reach the magnitude check below and clamp, not error.
    let exponent = match exponent_token {
        None => 0,
        Some(token) => {
            let (exp_negative, exp_digits) = match token.strip_prefix('-') {
                Some(digits) => (true, digits),
                None => (false, token.strip_prefix('+').unwrap_or(token)),
            };
            if exp_digits.is_empty() || !exp_digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let magnitude = exp_digits.parse::<i128>().unwrap_or(i128::MAX);
            if exp_negative {
                -magnitude
            } else {
                magnitude
            }
        }
    };
    // Checked arithmetic: a token like `1.5e-9223372036854775808`
    // would otherwise subtract past i128's floor (panic in checked
    // builds, wrap to a positive scale in release).
    let scale = exponent.checked_sub(i128::try_from(fraction.len()).ok()?)?;
    if scale < 0 {
        // The value is an integer only when the digits end in enough
        // zeros to cancel the negative power of ten.
        let needed = usize::try_from(scale.checked_neg()?).ok()?;
        let trailing = digits.chars().rev().take_while(|c| *c == '0').count();
        if trailing < needed {
            return None;
        }
        digits.truncate(digits.len() - needed);
    } else if scale > 0 {
        // Compare the *significant* digits against the budget before any
        // conversion: huge exponents saturate on every target (the usize
        // conversion itself must not fail on 32-bit), and leading zeros
        // never contribute magnitude (`0.000…001e43` is 100, not a
        // saturation).
        let significant = i128::try_from(digits.trim_start_matches('0').len()).ok()?;
        if significant.saturating_add(scale) > 40 {
            return Some(if negative { i128::MIN } else { i128::MAX });
        }
        digits.extend(std::iter::repeat_n('0', usize::try_from(scale).ok()?));
    }
    match digits.parse::<i128>() {
        Ok(magnitude) => Some(if negative { -magnitude } else { magnitude }),
        // Out of i128 range: saturate so `to_theme`'s real clamp applies.
        Err(_) if !digits.trim_start_matches('0').is_empty() => {
            Some(if negative { i128::MIN } else { i128::MAX })
        }
        Err(_) => None,
    }
}

impl ThemeExport {
    pub fn from_theme(theme: &Theme, mode: ThemeMode) -> Self {
        let theme = theme.sanitised();
        Self {
            accent: theme.accent.id().to_string(),
            radius_px: i128::from(theme.radius_px),
            font_scale_pct: i128::from(theme.font_scale_pct),
            preset: theme.preset.id().to_string(),
            mode: mode.id().to_string(),
        }
    }

    /// Validates an imported snapshot. Unknown ids are rejected with a human
    /// error instead of silently half-applying; radius and font scale are
    /// clamped to the wire type first (so any integer reaches the clamp)
    /// and then to the live theme's range.
    pub fn to_theme(&self) -> Result<(Theme, ThemeMode), String> {
        let accent = Accent::from_id(&self.accent)
            .ok_or_else(|| format!("unknown accent '{}'", self.accent))?;
        let preset = SurfacePreset::from_id(&self.preset)
            .ok_or_else(|| format!("unknown surface preset '{}'", self.preset))?;
        let mode = ThemeMode::from_id(&self.mode)
            .ok_or_else(|| format!("unknown color mode '{}'", self.mode))?;
        let theme = Theme {
            accent,
            radius_px: self.radius_px.clamp(0, i128::from(u8::MAX)) as u8,
            font_scale_pct: self.font_scale_pct.clamp(0, i128::from(u8::MAX)) as u8,
            preset,
        }
        .sanitised();
        Ok((theme, mode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_imports_clamp_instead_of_failing_deserialisation() {
        // 2^63 no longer fits i64: the wide wire type must still reach the
        // clamp (24 px maximum after sanitising) rather than erroring.
        let json = r#"{
            "accent": "indigo",
            "radius_px": 9223372036854775808,
            "font_scale_pct": 100,
            "preset": "shadcn",
            "mode": "dark"
        }"#;
        let snapshot: ThemeExport = serde_json::from_str(json).expect("wide integer parses");
        let (theme, mode) = snapshot.to_theme().expect("out-of-range clamps");
        assert_eq!(theme.radius_px, 24);
        assert_eq!(mode, ThemeMode::Dark);

        // Beyond i128 (2^127) still reaches the clamp instead of failing
        // the typed parse.
        let huge = r#"{
            "accent": "indigo",
            "radius_px": 170141183460469231731687303715884105728,
            "font_scale_pct": 100,
            "preset": "shadcn",
            "mode": "light"
        }"#;
        let snapshot: ThemeExport = serde_json::from_str(huge).expect("huge integer clamps");
        let (theme, _) = snapshot.to_theme().expect("out-of-range clamps");
        assert_eq!(theme.radius_px, 24);

        // Integral decimals import as their value; decimals that only
        // *round* to an integer are still rejected.
        let eight = r#"{"accent":"indigo","radius_px":8.0,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport = serde_json::from_str(eight).expect("8.0 is an integer");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 8);

        let rounding = r#"{"accent":"indigo","radius_px":8.0000000000000001,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        assert!(
            serde_json::from_str::<ThemeExport>(rounding).is_err(),
            "a nonzero fraction is not an integer even when f64 rounds it"
        );

        // Exponent forms are judged exactly too: 0.8e1 is 8, while
        // 80000000000000001e-16 only *rounds* to 8.
        let exponent = r#"{"accent":"indigo","radius_px":0.8e1,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport = serde_json::from_str(exponent).expect("0.8e1 is 8");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 8);

        let rounding_exp = r#"{"accent":"indigo","radius_px":80000000000000001e-16,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        assert!(serde_json::from_str::<ThemeExport>(rounding_exp).is_err());

        // Zero with a negative exponent is still zero.
        let zero = r#"{"accent":"indigo","radius_px":0e-1,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport = serde_json::from_str(zero).expect("0e-1 is 0");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 0);

        // Extreme exponents validate instead of panicking (checked
        // subtraction past i64::MIN) or wrapping into an acceptance.
        let underflow = r#"{"accent":"indigo","radius_px":1.5e-9223372036854775808,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        assert!(serde_json::from_str::<ThemeExport>(underflow).is_err());

        // Exponent magnitudes beyond i64 are judged by the significand,
        // not by the parse: a zero is a zero, an integer that large
        // saturates into the clamp, and a nonzero fraction stays
        // rejected. Both numeric fields behave the same.
        let zero_exponent = r#"{"accent":"indigo","radius_px":0e9223372036854775808,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport = serde_json::from_str(zero_exponent).expect("0e<huge> is 0");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 0);

        let saturating = r#"{"accent":"indigo","radius_px":1e9223372036854775808,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport =
            serde_json::from_str(saturating).expect("a huge positive exponent saturates");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 24);

        let saturating_font = r#"{"accent":"indigo","radius_px":8,"font_scale_pct":1e9223372036854775808,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport =
            serde_json::from_str(saturating_font).expect("font scale saturates too");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.font_scale_pct, 125);

        let huge_negative = r#"{"accent":"indigo","radius_px":1e-9223372036854775808,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        assert!(
            serde_json::from_str::<ThemeExport>(huge_negative).is_err(),
            "a nonzero significand with a hugely negative exponent is a fraction"
        );
        let huge_exponent = r#"{"accent":"indigo","radius_px":1e4294967296,"font_scale_pct":100,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport =
            serde_json::from_str(huge_exponent).expect("a huge exponent saturates");
        let (theme, _) = snapshot.to_theme().expect("clamps");
        assert_eq!(theme.radius_px, 24);

        // Non-integers stay rejected.
        let bad = r#"{"accent":"indigo","radius_px":1.5,"font_scale_pct":100,"preset":"shadcn","mode":"dark"}"#;
        assert!(serde_json::from_str::<ThemeExport>(bad).is_err());
    }

    #[test]
    fn accents_round_trip_through_their_ids() {
        for accent in Accent::ALL {
            assert_eq!(Accent::from_id(accent.id()), Some(accent));
        }
        assert_eq!(Accent::from_id("chartreuse"), None);
    }

    #[test]
    fn palettes_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for accent in Accent::ALL {
            let (accent_color, _, _) = accent.palette();
            assert!(
                seen.insert(accent_color),
                "{accent:?} reuses {accent_color}"
            );
            assert!(accent_color.starts_with('#'));
            assert_eq!(accent_color.len(), 7);
        }
    }

    #[test]
    fn variables_contain_the_selected_accent_and_radius() {
        let css = Theme {
            accent: Accent::Emerald,
            radius_px: 4,
            font_scale_pct: 110,
            ..Theme::default()
        }
        .css_variables(false);
        assert!(css.contains("--ra-accent: #059669;"));
        assert!(css.contains("--ra-radius: 4px;"));
        assert!(css.contains("--ra-font-scale: 110%;"));
    }

    #[test]
    fn modes_and_presets_round_trip_through_their_ids() {
        for mode in ThemeMode::ALL {
            assert_eq!(ThemeMode::from_id(mode.id()), Some(mode));
        }
        assert_eq!(ThemeMode::from_id("sepia"), None);
        assert_eq!(ThemeMode::default(), ThemeMode::System);

        for preset in SurfacePreset::ALL {
            assert_eq!(SurfacePreset::from_id(preset.id()), Some(preset));
        }
        assert_eq!(SurfacePreset::from_id("neumorphism"), None);
        assert_eq!(SurfacePreset::default(), SurfacePreset::Shadcn);
    }

    #[test]
    fn surface_palettes_are_triplets_and_differ_by_preset_and_mode() {
        // Note: tokens may legitimately coincide (shadcn dark muted == line,
        // both presets ship a white panel), so uniqueness is not asserted —
        // only the format and the mode/preset differences below.
        for preset in SurfacePreset::ALL {
            for palette in [preset.light_palette(), preset.dark_palette()] {
                for value in [
                    palette.surface,
                    palette.panel,
                    palette.muted,
                    palette.line,
                    palette.ink,
                    palette.subtle,
                ] {
                    let channels: Vec<u8> = value
                        .split(' ')
                        .map(|part| part.parse::<u8>().expect("rgb triplet"))
                        .collect();
                    assert_eq!(channels.len(), 3, "{value} is not an rgb triplet");
                }
            }
            assert_ne!(
                preset.light_palette().surface,
                preset.dark_palette().surface,
                "{preset:?} light and dark surfaces must differ"
            );
        }
        assert_ne!(
            SurfacePreset::Shadcn.light_palette().surface,
            SurfacePreset::Material.light_palette().surface,
            "presets must be visually distinct"
        );
    }

    #[test]
    fn surfaces_follow_the_requested_mode_and_preset() {
        let theme = Theme::default();
        let light = theme.variable_pairs(false);
        let dark = theme.variable_pairs(true);
        let light_map: std::collections::HashMap<_, _> = light.into_iter().collect();
        let dark_map: std::collections::HashMap<_, _> = dark.into_iter().collect();
        // shadcn default matches the shipped input.css values exactly.
        assert_eq!(light_map["--ra-surface"], "250 250 250");
        assert_eq!(dark_map["--ra-surface"], "9 9 11");
        assert_eq!(light_map["--ra-muted"], "244 244 245");
        assert!(light_map.contains_key("--ra-panel"));
        assert!(light_map.contains_key("--ra-line"));
        assert!(light_map.contains_key("--ra-ink"));
        assert!(light_map.contains_key("--ra-subtle"));

        let material = Theme {
            preset: SurfacePreset::Material,
            ..Theme::default()
        };
        let material_light: std::collections::HashMap<_, _> =
            material.variable_pairs(false).into_iter().collect();
        assert_eq!(material_light["--ra-surface"], "254 247 255");
        assert_ne!(
            material_light["--ra-ink"], light_map["--ra-ink"],
            "Material must restyle ink"
        );
    }

    #[test]
    fn export_snapshots_round_trip_and_reject_unknown_ids() {
        let theme = Theme {
            accent: Accent::Violet,
            radius_px: 12,
            font_scale_pct: 112,
            preset: SurfacePreset::Material,
        };
        let snapshot = ThemeExport::from_theme(&theme, ThemeMode::Dark);
        let json = serde_json::to_string(&snapshot).unwrap();
        let parsed: ThemeExport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snapshot);

        let (restored, mode) = parsed.to_theme().unwrap();
        assert_eq!(restored, theme);
        assert_eq!(mode, ThemeMode::Dark);

        let mut bad = snapshot.clone();
        bad.accent = "chartreuse".to_string();
        assert!(bad.to_theme().unwrap_err().contains("accent"));
        let mut bad = snapshot.clone();
        bad.preset = "neumorphism".to_string();
        assert!(bad.to_theme().unwrap_err().contains("preset"));
        let mut bad = snapshot;
        bad.mode = "sepia".to_string();
        assert!(bad.to_theme().unwrap_err().contains("mode"));
    }

    #[test]
    fn export_json_with_out_of_range_integers_parses_and_clamps() {
        // `-1` and `256` do not fit u8: they must reach the clamp as signed
        // values instead of failing deserialisation with a type error.
        let json = r#"{"accent":"rose","radius_px":-1,"font_scale_pct":256,"preset":"shadcn","mode":"light"}"#;
        let snapshot: ThemeExport = serde_json::from_str(json).unwrap();
        let (theme, mode) = snapshot.to_theme().unwrap();
        assert_eq!(theme.radius_px, 0);
        assert_eq!(theme.font_scale_pct, Theme::MAX_FONT_SCALE);
        assert_eq!(mode, ThemeMode::Light);

        let huge = r#"{"accent":"rose","radius_px":999999999999,"font_scale_pct":-999999999999,"preset":"shadcn","mode":"dark"}"#;
        let (theme, _) = serde_json::from_str::<ThemeExport>(huge)
            .unwrap()
            .to_theme()
            .unwrap();
        assert_eq!(theme.radius_px, Theme::MAX_RADIUS);
        assert_eq!(theme.font_scale_pct, Theme::MIN_FONT_SCALE);
    }

    #[test]
    fn export_clamps_wild_numbers_like_the_live_theme() {
        let snapshot = ThemeExport {
            accent: "rose".to_string(),
            radius_px: 250,
            font_scale_pct: 5,
            preset: "shadcn".to_string(),
            mode: "system".to_string(),
        };
        let (theme, mode) = snapshot.to_theme().unwrap();
        assert_eq!(theme.radius_px, Theme::MAX_RADIUS);
        assert_eq!(theme.font_scale_pct, Theme::MIN_FONT_SCALE);
        assert_eq!(mode, ThemeMode::System);
    }

    #[test]
    fn sanitise_clamps_out_of_range_values() {
        let clamped = Theme {
            accent: Accent::Amber,
            radius_px: 250,
            font_scale_pct: 5,
            ..Theme::default()
        }
        .sanitised();
        assert_eq!(clamped.radius_px, Theme::MAX_RADIUS);
        assert_eq!(clamped.font_scale_pct, Theme::MIN_FONT_SCALE);

        let high = Theme {
            accent: Accent::Rose,
            radius_px: 2,
            font_scale_pct: 250,
            ..Theme::default()
        }
        .sanitised();
        assert_eq!(high.radius_px, 2);
        assert_eq!(high.font_scale_pct, Theme::MAX_FONT_SCALE);

        let css = Theme {
            accent: Accent::Rose,
            radius_px: 250,
            font_scale_pct: 250,
            ..Theme::default()
        }
        .css_variables(false);
        assert!(css.contains("--ra-radius: 24px;"));
        assert!(css.contains("--ra-font-scale: 125%;"));
    }

    #[test]
    fn defaults_are_stable_and_serialisable() {
        let theme = Theme::default();
        assert_eq!(theme.accent, Accent::Indigo);
        let json = serde_json::to_string(&theme).unwrap();
        assert_eq!(serde_json::from_str::<Theme>(&json).unwrap(), theme);
    }
}
