//! Theme presets, appearance preferences and validated imports (AC-002).

use gpui_kit::component::theme::{
    Theme, ThemeColor, ThemeConfig, ThemeMode, ThemeSet, try_parse_color,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, rc::Rc};

const PRESETS: &str = include_str!("../../assets/themes.json");
/// Import format version this build understands.
pub const THEME_FORMAT: u32 = 1;
const SETTINGS_FILE: &str = "settings.toml";
const THEMES_DIR: &str = "themes";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Persisted appearance settings: one preferred preset per appearance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePrefs {
    pub mode: AppearanceMode,
    pub light: String,
    pub dark: String,
}

impl Default for ThemePrefs {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::System,
            light: "Paper".into(),
            dark: "Graphite".into(),
        }
    }
}

#[derive(Deserialize)]
struct VersionedSet {
    version: u32,
    #[serde(flatten)]
    set: ThemeSet,
}

/// WCAG 2 contrast ratio between two colors.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    fn luminance(c: Hsla) -> f32 {
        let c = c.to_rgb();
        let lin = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Parses and validates a versioned theme set. Every color must parse, and body text must
/// reach 4.5:1 against the background (falling back to kit defaults for omitted keys).
pub fn parse_theme_set(json: &str) -> Result<Vec<ThemeConfig>, String> {
    let raw: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("not valid JSON: {e}"))?;
    let versioned: VersionedSet =
        serde_json::from_value(raw.clone()).map_err(|e| format!("not a theme set: {e}"))?;
    if versioned.version != THEME_FORMAT {
        return Err(format!(
            "unsupported theme format version {} (expected {THEME_FORMAT})",
            versioned.version
        ));
    }
    if versioned.set.themes.is_empty() {
        return Err("theme set contains no themes".into());
    }
    for (i, theme) in versioned.set.themes.iter().enumerate() {
        let name = theme.name.trim();
        if name.is_empty() {
            return Err(format!("theme {i} has no name"));
        }
        let colors = raw["themes"][i]["colors"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        for (key, value) in &colors {
            let text = value
                .as_str()
                .ok_or_else(|| format!("{name}: {key} is not a string"))?;
            try_parse_color(text)
                .map_err(|_| format!("{name}: {key} has invalid color {text:?}"))?;
        }
        let defaults = if theme.mode.is_dark() {
            ThemeColor::dark()
        } else {
            ThemeColor::light()
        };
        let color = |key: &str, fallback: Hsla| {
            colors
                .get(key)
                .and_then(|v| v.as_str())
                .and_then(|s| try_parse_color(s).ok())
                .unwrap_or(fallback)
        };
        let ratio = contrast(
            color("foreground", defaults.foreground),
            color("background", defaults.background),
        );
        if ratio < 4.5 {
            return Err(format!("{name}: text contrast {ratio:.2}:1 is below 4.5:1"));
        }
    }
    Ok(versioned.set.themes)
}

/// Built-in and imported themes plus the user's preferences.
pub struct Appearance {
    pub prefs: ThemePrefs,
    pub themes: Vec<Rc<ThemeConfig>>,
    dir: Option<PathBuf>,
    /// Outcome of the last import or settings load, shown in Settings.
    pub notice: Option<Result<String, String>>,
}

impl Global for Appearance {}

impl Appearance {
    fn builtin() -> Vec<Rc<ThemeConfig>> {
        parse_theme_set(PRESETS)
            .expect("bundled presets are valid")
            .into_iter()
            .map(Rc::new)
            .collect()
    }

    /// Built-in presets and default preferences, with nothing read from or written to disk.
    pub fn in_memory() -> Self {
        Self {
            prefs: ThemePrefs::default(),
            themes: Self::builtin(),
            dir: None,
            notice: None,
        }
    }

    /// Loads preferences and previously imported themes from the config directory.
    pub fn load() -> Self {
        let mut this = Self::in_memory();
        this.dir = persistence::config_dir();
        let Some(dir) = this.dir.clone() else {
            return this;
        };
        match persistence::load::<ThemePrefs>(&dir.join(SETTINGS_FILE)) {
            Ok(prefs) => this.prefs = prefs,
            Err(e) => this.notice = Some(Err(format!("{e}; using defaults"))),
        }
        if let Ok(entries) = std::fs::read_dir(dir.join(THEMES_DIR)) {
            for path in entries.flatten().map(|e| e.path()) {
                let parsed = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|json| parse_theme_set(&json));
                match parsed {
                    Ok(themes) => this.add(themes),
                    Err(e) => this.notice = Some(Err(format!("{}: {e}", path.display()))),
                }
            }
        }
        this
    }

    fn add(&mut self, themes: Vec<ThemeConfig>) {
        for theme in themes {
            // An import never replaces a built-in or earlier theme of the same name.
            if !self.themes.iter().any(|t| t.name == theme.name) {
                self.themes.push(Rc::new(theme));
            }
        }
    }

    pub fn presets(&self, dark: bool) -> impl Iterator<Item = &Rc<ThemeConfig>> {
        self.themes.iter().filter(move |t| t.mode.is_dark() == dark)
    }

    fn find(&self, name: &str, dark: bool) -> Rc<ThemeConfig> {
        self.presets(dark)
            .find(|t| t.name == name)
            .or_else(|| self.presets(dark).next())
            .cloned()
            .expect("at least one preset per appearance")
    }

    pub fn save(&mut self) {
        if let Some(dir) = &self.dir
            && let Err(e) = persistence::save(&dir.join(SETTINGS_FILE), &self.prefs)
        {
            self.notice = Some(Err(format!("could not save settings: {e}")));
        }
    }

    /// Validates `json` and, when valid, stores it and makes its themes selectable.
    /// On failure nothing changes, so the current theme stays in effect.
    pub fn import(&mut self, file_name: &str, json: &str) -> Result<Vec<String>, String> {
        let themes = parse_theme_set(json)?;
        let names: Vec<String> = themes.iter().map(|t| t.name.to_string()).collect();
        if let Some(dir) = &self.dir {
            let dir = dir.join(THEMES_DIR);
            std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(dir.join(file_name), json))
                .map_err(|e| format!("could not store theme: {e}"))?;
        }
        self.add(themes);
        Ok(names)
    }
}

/// Applies the preferred preset for the effective appearance. `system_dark` is the OS
/// appearance, used in System mode.
pub fn apply(system_dark: bool, cx: &mut App) {
    let appearance = cx.global::<Appearance>();
    let light = appearance.find(&appearance.prefs.light, false);
    let dark = appearance.find(&appearance.prefs.dark, true);
    let mode = match appearance.prefs.mode {
        AppearanceMode::System if system_dark => ThemeMode::Dark,
        AppearanceMode::System => ThemeMode::Light,
        AppearanceMode::Light => ThemeMode::Light,
        AppearanceMode::Dark => ThemeMode::Dark,
    };
    {
        let theme = Theme::global_mut(cx);
        theme.light_theme = light;
        theme.dark_theme = dark;
    }
    Theme::change(mode, None, cx);
}

pub fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

#[cfg(test)]
mod tests {
    use super::{Appearance, AppearanceMode, apply, contrast, parse_theme_set};
    use gpui::TestAppContext;
    use gpui_kit::component::theme::Theme;

    #[test]
    fn bundled_presets_are_two_light_and_two_dark() {
        let a = Appearance::in_memory();
        assert_eq!(a.presets(false).count(), 2);
        assert_eq!(a.presets(true).count(), 2);
    }

    #[test]
    fn rejects_bad_version_colors_and_contrast() {
        let set = |version: u32, colors: &str| {
            format!(
                r#"{{"version":{version},"name":"x","themes":[{{"name":"Mine","mode":"dark","colors":{colors}}}]}}"#
            )
        };
        assert!(parse_theme_set(&set(1, r##"{"background":"#000000"}"##)).is_ok());
        assert!(
            parse_theme_set(&set(2, "{}"))
                .unwrap_err()
                .contains("version")
        );
        assert!(
            parse_theme_set(&set(1, r#"{"border":"not-a-color"}"#))
                .unwrap_err()
                .contains("border")
        );
        let low = set(1, r##"{"background":"#222222","foreground":"#333333"}"##);
        assert!(parse_theme_set(&low).unwrap_err().contains("contrast"));
        assert!(parse_theme_set("{").unwrap_err().contains("JSON"));
    }

    #[test]
    fn failed_import_keeps_existing_themes() {
        let mut a = Appearance::in_memory();
        let before = a.themes.len();
        assert!(
            a.import("bad.json", r#"{"version":9,"name":"x","themes":[]}"#)
                .is_err()
        );
        assert_eq!(a.themes.len(), before);
        let ok = r##"{"version":1,"name":"x","themes":[{"name":"Mine","mode":"light","colors":{"background":"#ffffff"}}]}"##;
        assert_eq!(a.import("mine.json", ok).unwrap(), ["Mine"]);
        assert_eq!(a.presets(false).count(), 3);
    }

    /// Text, secondary text, focus ring, chart series and warning stay legible in every preset.
    #[gpui::test]
    fn every_preset_meets_contrast_minimums(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Appearance::in_memory());
            let presets: Vec<(String, bool)> = cx
                .global::<Appearance>()
                .themes
                .iter()
                .map(|t| (t.name.to_string(), t.mode.is_dark()))
                .collect();
            for (name, dark) in presets {
                let prefs = &mut cx.global_mut::<Appearance>().prefs;
                prefs.mode = if dark {
                    AppearanceMode::Dark
                } else {
                    AppearanceMode::Light
                };
                if dark {
                    prefs.dark = name.clone()
                } else {
                    prefs.light = name.clone()
                }
                apply(false, cx);
                let t = Theme::global(cx);
                assert_eq!(t.theme_name().as_ref(), name);
                let bg = t.background;
                for (what, color, min) in [
                    ("text", t.foreground, 4.5),
                    ("muted text", t.muted_foreground, 4.5),
                    ("focus ring", t.ring, 3.0),
                    ("chart series", t.chart_1, 3.0),
                    ("warning", t.warning, 3.0),
                    ("header text", t.foreground, 4.5),
                ] {
                    let ratio = contrast(color, bg);
                    assert!(ratio >= min, "{name}: {what} contrast {ratio:.2} < {min}");
                }
                let header = contrast(t.foreground, t.title_bar);
                assert!(header >= 4.5, "{name}: header text contrast {header:.2}");
            }
        });
    }
}
