//! Light, dark or the system's appearance, and a theme for each. The choice is this machine's,
//! in `appearance.json` in katib's config folder. More theme sets are JSON files in gpui-kit's
//! format in its `themes` folder; katib reloads them when they change.

use std::{fs, io, path::Path};

use gpui_kit::{
    component::{Theme, ThemeMode, ThemeRegistry, highlighter::HighlightTheme},
    *,
};
use katib_agent::machine;
use serde::{Deserialize, Serialize};

const FILE: &str = "appearance.json";
/// Paper, Ink and Slate.
const BUNDLED: &str = include_str!("../themes/katib.json");

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub mode: Mode,
    /// The light theme's name; gpui-kit's default if unset or not found.
    pub light: Option<String>,
    /// The dark theme's name; gpui-kit's default if unset or not found.
    pub dark: Option<String>,
}

impl Global for Appearance {}

impl Appearance {
    /// The saved choice; the default if there is none or it does not parse.
    fn load(dir: &Path) -> Self {
        let Ok(text) = fs::read_to_string(dir.join(FILE)) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("katib: {}: {e}", dir.join(FILE).display());
            Self::default()
        })
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(FILE), serde_json::to_string_pretty(self)?)
    }
}

/// Load the bundled themes, watch the themes folder, and apply the saved choice.
pub fn init(cx: &mut App) {
    let dir = machine::config_dir();
    cx.set_global(dir.as_deref().map(Appearance::load).unwrap_or_default());
    add_bundled(cx);
    // A reload keeps only gpui-kit's defaults and the folder's themes.
    cx.observe_global::<ThemeRegistry>(|cx| {
        add_bundled(cx);
        apply(None, cx);
    })
    .detach();
    if let Some(dir) = dir {
        let watched = ThemeRegistry::watch_dir(dir.join("themes"), cx, |cx| apply(None, cx));
        if let Err(e) = watched {
            eprintln!("katib: cannot watch the themes folder: {e}");
        }
    }
    apply(None, cx);
}

/// The saved choice.
pub fn current(cx: &App) -> &Appearance {
    cx.global::<Appearance>()
}

/// Save and apply a new choice.
pub fn set(appearance: Appearance, cx: &mut App) -> io::Result<()> {
    cx.set_global(appearance);
    apply(None, cx);
    let dir = machine::config_dir().ok_or_else(|| io::Error::other("no config folder"))?;
    current(cx).save(&dir)
}

/// Follow a change in the system's appearance, if the choice is to.
pub fn follow(window: &Window, cx: &mut App) {
    if current(cx).mode == Mode::System {
        apply(Some(window), cx);
    }
}

/// The names of the themes for `mode`, sorted, and the one in effect.
pub fn themes(mode: ThemeMode, cx: &App) -> (Vec<SharedString>, SharedString) {
    let mut names: Vec<_> = ThemeRegistry::global(cx)
        .themes()
        .values()
        .filter(|t| t.mode == mode)
        .map(|t| t.name.clone())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    let theme = Theme::global(cx);
    let chosen = if mode.is_dark() {
        &theme.dark_theme
    } else {
        &theme.light_theme
    };
    (names, chosen.name.clone())
}

fn add_bundled(cx: &mut App) {
    // Changing the registry wakes its observers, this one among them.
    let present = ThemeRegistry::global(cx).themes().contains_key("Paper");
    if !present && let Err(e) = ThemeRegistry::global_mut(cx).load_themes_from_str(BUNDLED) {
        eprintln!("katib: the bundled themes: {e}");
    }
}

fn apply(window: Option<&Window>, cx: &mut App) {
    let appearance = current(cx).clone();
    let registry = ThemeRegistry::global(cx);
    let find = |name: &Option<String>, mode: ThemeMode| {
        name.as_deref()
            .and_then(|n| registry.themes().get(n))
            .filter(|t| t.mode == mode)
            .unwrap_or(&registry.default_themes()[&mode])
            .clone()
    };
    let light = find(&appearance.light, ThemeMode::Light);
    let dark = find(&appearance.dark, ThemeMode::Dark);
    let mode = match appearance.mode {
        Mode::Light => ThemeMode::Light,
        Mode::Dark => ThemeMode::Dark,
        Mode::System => window
            .map_or_else(|| cx.window_appearance(), |w| w.appearance())
            .into(),
    };
    let lacks_syntax = if mode.is_dark() { &dark } else { &light }
        .highlight
        .is_none();
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(mode, None, cx);
    // A theme without syntax colours keeps the last theme's, which may be for the other mode.
    if lacks_syntax {
        Theme::global_mut(cx).highlight_theme = if mode.is_dark() {
            HighlightTheme::default_dark()
        } else {
            HighlightTheme::default_light()
        };
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Appearance, BUNDLED, FILE, Mode};
    use gpui_kit::component::{ThemeConfigColors, ThemeMode, ThemeSet};

    #[test]
    fn the_choice_round_trips() {
        let dir = crate::test_dir("appearance");
        assert_eq!(Appearance::load(&dir), Appearance::default());
        let chosen = Appearance {
            mode: Mode::Dark,
            light: Some("Paper".into()),
            dark: None,
        };
        chosen.save(&dir).unwrap();
        assert_eq!(Appearance::load(&dir), chosen);
        fs::write(dir.join(FILE), "{\"mode\": \"dusk\"}").unwrap();
        assert_eq!(Appearance::load(&dir), Appearance::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_bundled_themes_parse_with_known_keys() {
        let set: ThemeSet = serde_json::from_str(BUNDLED).unwrap();
        let modes: Vec<_> = set
            .themes
            .iter()
            .map(|t| (t.name.as_ref(), t.mode))
            .collect();
        assert_eq!(
            modes,
            [
                ("Paper", ThemeMode::Light),
                ("Ink", ThemeMode::Dark),
                ("Slate", ThemeMode::Dark)
            ]
        );
        // gpui-kit ignores an unknown key, so a misspelt one would leave its default colour.
        let raw: serde_json::Value = serde_json::from_str(BUNDLED).unwrap();
        for theme in raw["themes"].as_array().unwrap() {
            let colors = &theme["colors"];
            let parsed: ThemeConfigColors = serde_json::from_value(colors.clone()).unwrap();
            let kept = serde_json::to_value(parsed).unwrap();
            for key in colors.as_object().unwrap().keys() {
                assert!(!kept[key].is_null(), "{}: {key}", theme["name"]);
            }
        }
    }
}
