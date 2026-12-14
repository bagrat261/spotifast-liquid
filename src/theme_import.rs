//! Clean-room MIT generic importer for Spicetify `color.ini` schemes and a
//! documented subset of Spicetify/Liquify CSS custom properties (`--spice-*`,
//! `--liquify-*`).
//!
//! Transparency rule: arbitrary CSS selectors, layout rewrites, `@keyframes`,
//! `backdrop-filter`, and SVG `url(#...)` displacement filters are NEVER falsely
//! claimed as supported — they are explicitly counted and surfaced in `diagnostics`.

use std::collections::BTreeMap;
use std::path::Path;

use egui::Color32;
use serde::{Deserialize, Serialize};

use crate::experimental_prefs::{LiquidGlassPrefs, LiquidGlassVariant};
use crate::theme::Palette;

/// Maximum theme file size accepted for local import (2 MiB).
pub const MAX_THEME_IMPORT_BYTES: u64 = 2 * 1024 * 1024;

/// Result of importing a Spicetify `color.ini` or CSS file.
#[derive(Clone, Debug)]
pub struct ImportedThemeBundle {
    pub name: String,
    pub scheme: String,
    pub available_schemes: Vec<String>,
    pub palette: Palette,
    /// Optional suggested Liquid Glass overrides parsed from `--liquify-*` variables.
    pub suggested_blur: Option<f32>,
    pub suggested_corner_radius: Option<f32>,
    pub suggested_transparency: Option<f32>,
    /// Transparent diagnostics listing mapped tokens and skipped unsupported CSS rules.
    pub diagnostics: Vec<String>,
}

/// Parses a standard Spicetify `color.ini` file into a `Palette`.
pub fn parse_spicetify_color_ini(
    content: &str,
    name: &str,
    scheme_hint: Option<&str>,
) -> Result<ImportedThemeBundle, String> {
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current_section = "Base".to_string();

    for raw in content.trim_start_matches('\u{feff}').lines() {
        let line = raw.split([';', '#']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let s = sec.trim();
            if !s.is_empty() {
                current_section = s.to_string();
                sections.entry(current_section.clone()).or_default();
            }
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() && !val.is_empty() {
                sections
                    .entry(current_section.clone())
                    .or_default()
                    .insert(key, val);
            }
        }
    }

    if sections.is_empty() {
        return Err("No valid [Scheme] sections or color keys found in color.ini".into());
    }

    let available_schemes: Vec<String> = sections.keys().cloned().collect();
    let chosen_scheme = scheme_hint
        .and_then(|h| {
            available_schemes
                .iter()
                .find(|s| s.eq_ignore_ascii_case(h))
                .cloned()
        })
        .unwrap_or_else(|| available_schemes[0].clone());

    let map = sections
        .get(&chosen_scheme)
        .ok_or_else(|| "Selected scheme missing".to_string())?;

    let (palette, mapped_count, skipped_keys) = map_spicetify_tokens_to_palette(map);
    if mapped_count == 0 {
        return Err(format!(
            "Scheme '[{chosen_scheme}]' contained no recognizable hex/RGB color tokens"
        ));
    }

    let mut diagnostics = vec![format!(
        "Imported {mapped_count} color token(s) from color.ini scheme '[{chosen_scheme}]'."
    )];
    if available_schemes.len() > 1 {
        diagnostics.push(format!(
            "Available schemes in file: {}",
            available_schemes.join(", ")
        ));
    }
    if !skipped_keys.is_empty() {
        diagnostics.push(format!(
            "Ignored {} unrecognized/non-color INI key(s): {}",
            skipped_keys.len(),
            skipped_keys.into_iter().take(6).collect::<Vec<_>>().join(", ")
        ));
    }
    if mapped_count <= 3 {
        diagnostics.push(
            "Note: Minimal color.ini detected (e.g. Liquify base); visual glass effects are provided by Spotifast's native Liquid Glass renderer rather than Chromium user.css."
                .into(),
        );
    }

    Ok(ImportedThemeBundle {
        name: name.to_string(),
        scheme: chosen_scheme,
        available_schemes,
        palette,
        suggested_blur: None,
        suggested_corner_radius: None,
        suggested_transparency: None,
        diagnostics,
    })
}

/// Parses a supported subset of Spicetify (`--spice-*`) and Liquify (`--liquify-*`)
/// CSS custom properties from a `user.css` file, explicitly reporting all skipped
/// arbitrary CSS selector rules so full CSS compatibility is never falsely implied.
pub fn parse_spicetify_css_variables(content: &str, name: &str) -> Result<ImportedThemeBundle, String> {
    let cleaned = strip_css_comments(content.trim_start_matches('\u{feff}'));
    let mut color_tokens: BTreeMap<String, String> = BTreeMap::new();
    let mut suggested_blur: Option<f32> = None;
    let mut suggested_corner_radius: Option<f32> = None;
    let mut suggested_transparency: Option<f32> = None;
    let mut unsupported_rules = 0usize;
    let mut has_obfuscated_selectors = false;
    let mut has_svg_or_backdrop = false;

    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains("backdrop-filter") || line.contains("feDisplacementMap") || line.contains("url(#") {
            has_svg_or_backdrop = true;
        }
        if line.contains('{') && !line.starts_with(":root") && !line.starts_with("@") {
            unsupported_rules += 1;
            if looks_like_webpack_hash_selector(line) {
                has_obfuscated_selectors = true;
            }
        }
        // Extract `--var-name: value;` declarations in both formatted and single-line/minified CSS.
        for part in line.split([';', '{', '}']) {
            let p = part.trim();
            if let Some(rest) = p.strip_prefix("--")
                && let Some((var_name, raw_val)) = rest.split_once(':')
            {
                let vname = var_name.trim().to_ascii_lowercase();
                let val = raw_val.trim();
                if let Some(spice_key) = vname.strip_prefix("spice-") {
                    if !spice_key.starts_with("rgb-") && parse_css_color(val).is_some() {
                        color_tokens.insert(spice_key.to_string(), val.to_string());
                    }
                } else if vname.contains("blur") {
                    if let Some(px) = parse_css_px(val) {
                        suggested_blur = Some((px / 18.0).clamp(0.0, 1.0));
                    }
                } else if vname.contains("radius") {
                    if let Some(px) = parse_css_px(val) {
                        suggested_corner_radius = Some(px.clamp(4.0, 28.0));
                    }
                } else if vname.contains("opacity") || vname.contains("brightness") {
                    if let Some(frac) = parse_css_fraction(val) {
                        suggested_transparency = Some(frac.clamp(0.35, 0.92));
                    }
                }
            }
        }
    }

    let (palette, mapped_count, _) = map_spicetify_tokens_to_palette(&color_tokens);
    let any_numeric = suggested_blur.is_some()
        || suggested_corner_radius.is_some()
        || suggested_transparency.is_some();

    if mapped_count == 0 && !any_numeric {
        return Err(
            "No supported --spice-* color tokens or --liquify-* numeric variables found in CSS file"
                .into(),
        );
    }

    let mut diagnostics = vec![format!(
        "Imported {mapped_count} --spice-* color variable(s) and {} numeric glass variable(s) from CSS.",
        usize::from(suggested_blur.is_some())
            + usize::from(suggested_corner_radius.is_some())
            + usize::from(suggested_transparency.is_some())
    )];
    if unsupported_rules > 0 {
        diagnostics.push(format!(
            "Skipped {unsupported_rules} arbitrary Chromium DOM CSS selector rule(s) (unsupported in native egui)."
        ));
    }
    if has_obfuscated_selectors {
        diagnostics.push(
            "Detected Spotify Webpack hashed CSS selectors (ignored safely; native Liquid Glass styles Spotifast panels directly)."
                .into(),
        );
    }
    if has_svg_or_backdrop {
        diagnostics.push(
            "CSS backdrop-filter / SVG url(#...) filters are mapped to Spotifast's native GPU shader rather than a browser engine."
                .into(),
        );
    }

    Ok(ImportedThemeBundle {
        name: name.to_string(),
        scheme: "CSS Variables".into(),
        available_schemes: vec!["CSS Variables".into()],
        palette,
        suggested_blur,
        suggested_corner_radius,
        suggested_transparency,
        diagnostics,
    })
}

/// Imports a local `.ini` (`color.ini`) or `.css` (`user.css`) theme file safely.
pub fn import_theme_file(path: &Path) -> Result<ImportedThemeBundle, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Cannot read '{}': {e}", path.display()))?;
    if meta.len() == 0 || meta.len() > MAX_THEME_IMPORT_BYTES {
        return Err(format!(
            "Theme file size ({} bytes) must be between 1 byte and 2 MiB.",
            meta.len()
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    let content = String::from_utf8(bytes)
        .map_err(|_| "Theme file must be valid UTF-8.".to_string())?;
    let name = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("themes"))
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("Imported Theme");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("css") => parse_spicetify_css_variables(&content, name),
        _ => parse_spicetify_color_ini(&content, name, None),
    }
}

fn map_spicetify_tokens_to_palette(
    tokens: &BTreeMap<String, String>,
) -> (Palette, usize, Vec<String>) {
    // Infer dark vs light base palette from `main` or `background` token luminance first.
    let main_color = tokens
        .get("main")
        .or_else(|| tokens.get("background"))
        .and_then(|v| parse_css_color(v));
    let is_dark = main_color.map_or(true, |c| relative_luma(c) < 0.45);
    let mut palette = if is_dark {
        Palette::dark()
    } else {
        Palette::light()
    };

    let mut mapped = 0usize;
    let mut skipped = Vec::new();

    for (key, raw_val) in tokens {
        let Some(col) = parse_css_color(raw_val) else {
            skipped.push(key.clone());
            continue;
        };
        let used = match key.as_str() {
            "main" | "background" | "main-elevated" => {
                palette.window = col;
                true
            }
            "sidebar" | "player" => {
                palette.panel = col;
                true
            }
            "card" | "highlight" => {
                palette.surface = col;
                true
            }
            "highlight-elevated" | "tab-active" => {
                palette.surface_hover = col;
                true
            }
            "selected-row" => {
                palette.surface_active = col;
                true
            }
            "misc" | "button-disabled" => {
                palette.outline = col;
                true
            }
            "text" => {
                palette.text = col;
                true
            }
            "subtext" => {
                palette.secondary = col;
                true
            }
            "button" | "accent" => {
                palette.accent = col;
                true
            }
            "button-active" => {
                palette.accent_hover = col;
                true
            }
            "notification-error" => {
                palette.danger = col;
                true
            }
            "notification" => {
                palette.warning = col;
                true
            }
            "shadow" => {
                palette.shadow = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 140);
                true
            }
            _ => false,
        };
        if used {
            mapped += 1;
        } else {
            skipped.push(key.clone());
        }
    }

    palette.dark = is_dark;
    palette.on_accent = if relative_luma(palette.accent) > 0.52 {
        Color32::from_rgb(12, 16, 20)
    } else {
        Color32::WHITE
    };
    (palette, mapped, skipped)
}

/// Parses hex (`RRGGBB`, `#RRGGBB`, `#RGB`, `#RRGGBBAA`) or `rgb(r, g, b)` / `rgba(r, g, b, a)`.
pub fn parse_css_color(raw: &str) -> Option<Color32> {
    let s = raw.trim().trim_end_matches("!important").trim();
    if let Some(hex) = s.strip_prefix('#').or_else(|| {
        (matches!(s.len(), 3 | 6 | 8) && s.chars().all(|c| c.is_ascii_hexdigit())).then_some(s)
    }) {
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                return Some(Color32::from_rgb(r, g, b));
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                return Some(Color32::from_rgb(r, g, b));
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                return Some(Color32::from_rgba_unmultiplied(r, g, b, a));
            }
            _ => return None,
        }
    }

    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|v| v.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split([',', '/']).map(str::trim).filter(|x| !x.is_empty()).collect();
        if parts.len() >= 3 {
            let r: u8 = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let g: u8 = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let b: u8 = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let a = if let Some(a_str) = parts.get(3) {
                if let Some(pct) = a_str.strip_suffix('%') {
                    (pct.parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8
                } else {
                    (a_str.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8
                }
            } else {
                255
            };
            return Some(Color32::from_rgba_unmultiplied(r, g, b, a));
        }
    }
    None
}

fn parse_css_px(raw: &str) -> Option<f32> {
    let s = raw.trim().trim_end_matches("!important").trim();
    let num = s.strip_suffix("px").unwrap_or(s).trim();
    num.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_css_fraction(raw: &str) -> Option<f32> {
    let s = raw.trim().trim_end_matches("!important").trim();
    if let Some(pct) = s.strip_suffix('%') {
        return pct
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v / 100.0);
    }
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn strip_css_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 2..].find("*/") {
            rest = &rest[start + 2 + end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn looks_like_webpack_hash_selector(line: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .any(|tok| {
            tok.len() >= 14
                && tok.chars().any(|c| c.is_ascii_uppercase())
                && tok.chars().any(|c| c.is_ascii_lowercase())
                && tok.chars().any(|c| c.is_ascii_digit())
        })
}

fn relative_luma(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

/// Reusable saved or built-in custom theme scheme for the Native Theme Manager.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedThemeScheme {
    pub name: String,
    pub palette: Palette,
    pub liquid_glass: bool,
    pub variant: LiquidGlassVariant,
    pub transparency: f32,
    pub corner_radius: f32,
    pub blur_strength: f32,
}

/// Four clean-room MIT curated color schemes shipped with the Native Theme Manager.
pub fn builtin_custom_schemes() -> Vec<SavedThemeScheme> {
    let mut emerald = Palette::dark();
    emerald.accent = Color32::from_rgb(0x1E, 0xD7, 0x60);
    emerald.accent_hover = Color32::from_rgb(0x3B, 0xE4, 0x77);
    emerald.window = Color32::from_rgb(0x0B, 0x12, 0x10);
    emerald.panel = Color32::from_rgb(0x10, 0x1A, 0x17);

    let mut aurora = Palette::dark();
    aurora.accent = Color32::from_rgb(0xA8, 0x55, 0xF7);
    aurora.accent_hover = Color32::from_rgb(0xC0, 0x84, 0xFC);
    aurora.window = Color32::from_rgb(0x0F, 0x0D, 0x1A);
    aurora.panel = Color32::from_rgb(0x17, 0x14, 0x26);

    let mut nordic = Palette::dark();
    nordic.accent = Color32::from_rgb(0x88, 0xC0, 0xD0);
    nordic.accent_hover = Color32::from_rgb(0x8F, 0xBC, 0xBB);
    nordic.window = Color32::from_rgb(0x2E, 0x34, 0x40);
    nordic.panel = Color32::from_rgb(0x24, 0x29, 0x33);
    nordic.surface = Color32::from_rgb(0x3B, 0x42, 0x52);

    let mut frost = Palette::light();
    frost.accent = Color32::from_rgb(0x02, 0x84, 0xC7);
    frost.accent_hover = Color32::from_rgb(0x03, 0x69, 0xA1);
    frost.window = Color32::from_rgb(0xF1, 0xF5, 0xF9);
    frost.panel = Color32::from_rgb(0xE2, 0xE8, 0xF0);

    vec![
        SavedThemeScheme {
            name: "Midnight Emerald".into(),
            palette: emerald,
            liquid_glass: true,
            variant: LiquidGlassVariant::Dark,
            transparency: 0.72,
            corner_radius: 16.0,
            blur_strength: 0.65,
        },
        SavedThemeScheme {
            name: "Aurora Violet".into(),
            palette: aurora,
            liquid_glass: true,
            variant: LiquidGlassVariant::Oled,
            transparency: 0.78,
            corner_radius: 18.0,
            blur_strength: 0.72,
        },
        SavedThemeScheme {
            name: "Nordic Slate".into(),
            palette: nordic,
            liquid_glass: true,
            variant: LiquidGlassVariant::Dark,
            transparency: 0.76,
            corner_radius: 14.0,
            blur_strength: 0.60,
        },
        SavedThemeScheme {
            name: "Daylight Frost".into(),
            palette: frost,
            liquid_glass: true,
            variant: LiquidGlassVariant::Light,
            transparency: 0.74,
            corner_radius: 16.0,
            blur_strength: 0.68,
        },
    ]
}

fn hex6(c: Color32) -> String {
    format!("{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// Exports the active Spotifast theme & palette as a Spicetify-compatible `color.ini`.
pub fn export_spicetify_color_ini(scheme_name: &str, palette: &Palette, lg: &LiquidGlassPrefs) -> String {
    let clean_name: String = scheme_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == ' ')
        .collect();
    let header = if clean_name.trim().is_empty() {
        "SpotifastCustom"
    } else {
        clean_name.trim()
    };
    format!(
        "; Exported by Spotifast Native Theme Manager (MIT clean-room)\n\
         ; Liquid Glass native parameters: enabled={}, variant={:?}, opacity={:.2}, radius={:.0}px, frost={:.2}\n\
         [{header}]\n\
         text               = {}\n\
         subtext            = {}\n\
         main               = {}\n\
         sidebar            = {}\n\
         player             = {}\n\
         card               = {}\n\
         shadow             = {}\n\
         selected-row       = {}\n\
         button             = {}\n\
         button-active      = {}\n\
         button-disabled    = {}\n\
         notification       = {}\n\
         notification-error = {}\n",
        lg.enabled,
        lg.variant,
        lg.transparency,
        lg.corner_radius,
        lg.blur_strength,
        hex6(palette.text),
        hex6(palette.secondary),
        hex6(palette.window),
        hex6(palette.panel),
        hex6(palette.panel),
        hex6(palette.surface),
        hex6(palette.shadow),
        hex6(palette.surface_active),
        hex6(palette.accent),
        hex6(palette.accent_hover),
        hex6(palette.dim),
        hex6(palette.overlay),
        hex6(palette.danger),
    )
}

/// Exports the active theme as a full Spotifast JSON theme preset.
pub fn export_spotifast_theme_json(
    name: &str,
    palette: &Palette,
    lg: &LiquidGlassPrefs,
) -> Result<String, String> {
    let scheme = SavedThemeScheme {
        name: name.to_string(),
        palette: *palette,
        liquid_glass: lg.enabled,
        variant: lg.variant,
        transparency: lg.transparency,
        corner_radius: lg.corner_radius,
        blur_strength: lg.blur_strength,
    };
    serde_json::to_string_pretty(&scheme).map_err(|e| format!("Failed to serialize theme JSON: {e}"))
}

/// Parses a Spotifast JSON theme preset exported by `export_spotifast_theme_json`.
pub fn import_spotifast_theme_json(content: &str) -> Result<SavedThemeScheme, String> {
    let mut scheme: SavedThemeScheme = serde_json::from_str(content)
        .map_err(|e| format!("Invalid Spotifast theme JSON: {e}"))?;
    scheme.transparency = scheme.transparency.clamp(0.35, 0.92);
    scheme.corner_radius = scheme.corner_radius.clamp(4.0, 28.0);
    scheme.blur_strength = scheme.blur_strength.clamp(0.0, 1.0);
    Ok(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_spicetify_color_ini_dark_and_light_schemes() {
        let ini = r#"
[CatppuccinMocha]
text               = CDD6F4
subtext            = A6ADC8
main               = 1E1E2E
sidebar            = 181825
player             = 181825
card               = 313244
shadow             = 11111B
button             = CBA6F7
button-active      = B4BEFE
notification-error = F38BA8

[CatppuccinLatte]
text               = 4C4F69
subtext            = 6C6F85
main               = EFF1F5
sidebar            = E6E9EF
button             = 8839EF
"#;
        let dark = parse_spicetify_color_ini(ini, "Catppuccin", Some("CatppuccinMocha")).unwrap();
        assert!(dark.palette.dark);
        assert_eq!(dark.palette.window, Color32::from_rgb(0x1E, 0x1E, 0x2E));
        assert_eq!(dark.palette.accent, Color32::from_rgb(0xCB, 0xA6, 0xF7));
        assert_eq!(dark.available_schemes.len(), 2);

        let light = parse_spicetify_color_ini(ini, "Catppuccin", Some("CatppuccinLatte")).unwrap();
        assert!(!light.palette.dark);
        assert_eq!(light.palette.window, Color32::from_rgb(0xEF, 0xF1, 0xF5));
    }

    #[test]
    fn parses_liquify_css_variables_and_honestly_reports_skipped_dom_selectors() {
        let css = r#"
:root {
  --spice-text: #ffffff;
  --spice-main: #0c1018;
  --spice-button: #38bdf8;
  --liquify-bg-blur: 12px;
  --liquify-layout-radius: 20px;
  --liquify-opacity: 75%;
}
.ATzSlFakPhgCcp6m2wgQ {
  backdrop-filter: blur(12px) url(#liquify-filter);
}
"#;
        let imported = parse_spicetify_css_variables(css, "Liquify Test").unwrap();
        assert_eq!(imported.palette.accent, Color32::from_rgb(0x38, 0xBD, 0xF8));
        assert!((imported.suggested_blur.unwrap() - (12.0 / 18.0)).abs() < 0.01);
        assert_eq!(imported.suggested_corner_radius, Some(20.0));
        assert_eq!(imported.suggested_transparency, Some(0.75));
        assert!(
            imported
                .diagnostics
                .iter()
                .any(|d| d.contains("Skipped 1 arbitrary Chromium DOM CSS selector"))
        );
        assert!(
            imported
                .diagnostics
                .iter()
                .any(|d| d.contains("Webpack hashed CSS selectors"))
        );
    }
}
