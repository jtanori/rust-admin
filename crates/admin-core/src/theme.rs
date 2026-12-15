//! Theme tokens.
//!
//! A theme is data, not a stylesheet rewrite: presets carry the accent and
//! surface colours, and [`Theme::css_variables`] renders them as CSS custom
//! properties. Applying the result to a root element makes every component that
//! reads `var(--ra-*)` follow the theme.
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

/// The configurable surface of the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub accent: Accent,
    /// Corner radius in pixels; clamped to 0-24 by [`Theme::sanitised`].
    pub radius_px: u8,
    /// Base font size percentage; clamped to 80-125.
    pub font_scale_pct: u8,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Accent::Indigo,
            radius_px: 8,
            font_scale_pct: 100,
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
    /// output easy to diff and to test.
    pub fn css_variables(&self) -> String {
        self.variable_pairs()
            .iter()
            .map(|(name, value)| format!("{name}: {value};\n"))
            .collect()
    }

    /// The same declarations as `(property, value)` pairs, for callers that
    /// set each custom property on a DOM element style (`set_property`) instead
    /// of injecting a stylesheet.
    pub fn variable_pairs(&self) -> Vec<(&'static str, String)> {
        let sanitised = self.sanitised();
        let (accent, accent_hover, accent_fg) = sanitised.accent.palette();
        vec![
            ("--ra-accent", accent.to_string()),
            ("--ra-accent-hover", accent_hover.to_string()),
            ("--ra-accent-fg", accent_fg.to_string()),
            ("--ra-radius", format!("{}px", sanitised.radius_px)),
            ("--ra-font-scale", format!("{}%", sanitised.font_scale_pct)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
        .css_variables();
        assert!(css.contains("--ra-accent: #059669;"));
        assert!(css.contains("--ra-radius: 4px;"));
        assert!(css.contains("--ra-font-scale: 110%;"));
    }

    #[test]
    fn sanitise_clamps_out_of_range_values() {
        let clamped = Theme {
            accent: Accent::Amber,
            radius_px: 250,
            font_scale_pct: 5,
        }
        .sanitised();
        assert_eq!(clamped.radius_px, Theme::MAX_RADIUS);
        assert_eq!(clamped.font_scale_pct, Theme::MIN_FONT_SCALE);

        let high = Theme {
            accent: Accent::Rose,
            radius_px: 2,
            font_scale_pct: 250,
        }
        .sanitised();
        assert_eq!(high.radius_px, 2);
        assert_eq!(high.font_scale_pct, Theme::MAX_FONT_SCALE);

        let css = Theme {
            accent: Accent::Rose,
            radius_px: 250,
            font_scale_pct: 250,
        }
        .css_variables();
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
