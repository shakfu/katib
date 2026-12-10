//! Light, dark or the system's appearance, a theme for each, and the note and code fonts. The
//! choice is this machine's, in `appearance.json` in katib's config folder. More theme sets are JSON files in gpui-kit's
//! format in its `themes` folder; katib reloads them when they change.

use std::{fs, io, path::Path, rc::Rc};

use gpui_kit::{
    component::{
        Theme, ThemeConfig, ThemeMode, ThemeRegistry, ThemeSet, highlighter::HighlightTheme,
    },
    *,
};
use katib_agent::machine;
use katib_editor::NoteFont;
use serde::{Deserialize, Serialize};

const FILE: &str = "appearance.json";
/// Paper, Ink and Slate.
const BUNDLED: &str = include_str!("../themes/katib.json");
/// The font sizes Settings offers, in pixels; a size outside them in the file is clamped.
pub const SIZES: std::ops::RangeInclusive<f32> = 9.0..=32.0;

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
    /// Live mode's text font; the interface font if unset.
    pub note_font: Option<String>,
    /// Live mode's body size in pixels; headings scale with it. The interface size if unset.
    pub note_size: Option<f32>,
    /// The font of code blocks and raw mode; the theme's, else gpui-kit's, if unset.
    pub code_font: Option<String>,
    pub code_size: Option<f32>,
}

impl Global for Appearance {}

/// The bundled themes, kept out of gpui-kit's registry: a reload of the themes folder drops
/// every registered theme that is not in the folder.
struct Bundled(Vec<Rc<ThemeConfig>>);

impl Global for Bundled {}

/// gpui-kit's code font and size, before any choice: what an unset code font returns to.
struct CodeDefault(SharedString, Pixels);

impl Global for CodeDefault {}

/// The installed font families, read when Settings first needs them.
struct Fonts(Vec<SharedString>);

impl Global for Fonts {}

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
    init_in(machine::config_dir(), cx);
}

/// [`init`] with the config folder `dir`.
fn init_in(dir: Option<std::path::PathBuf>, cx: &mut App) {
    cx.set_global(dir.as_deref().map(Appearance::load).unwrap_or_default());
    let bundled = serde_json::from_str::<ThemeSet>(BUNDLED).map_or_else(
        |e| {
            eprintln!("katib: the bundled themes: {e}");
            Vec::new()
        },
        |set| set.themes.into_iter().map(Rc::new).collect(),
    );
    cx.set_global(Bundled(bundled));
    let theme = Theme::global(cx);
    cx.set_global(CodeDefault(
        theme.mono_font_family.clone(),
        theme.mono_font_size,
    ));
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

/// Read the installed font families for [`fonts`], once: listing them takes the platform
/// milliseconds, and Settings renders on every pointer move.
pub fn load_fonts(cx: &mut App) {
    if !cx.has_global::<Fonts>() {
        let names = cx.text_system().all_font_names();
        let visible = names.into_iter().filter(|n| !n.starts_with('.'));
        cx.set_global(Fonts(visible.map(SharedString::from).collect()));
    }
}

/// The installed font families, without the hidden system ones; empty before [`load_fonts`].
pub fn fonts(cx: &App) -> &[SharedString] {
    cx.try_global::<Fonts>().map_or(&[], |f| &f.0)
}

/// The note size and code size in effect, for Settings to show when none is chosen.
pub fn sizes(cx: &App) -> (Pixels, Pixels) {
    let note = cx.try_global::<NoteFont>().and_then(|f| f.size);
    let theme = Theme::global(cx);
    (note.unwrap_or(theme.font_size), theme.mono_font_size)
}

/// The names of the themes for `mode`, sorted, and the one in effect.
pub fn themes(mode: ThemeMode, cx: &App) -> (Vec<SharedString>, SharedString) {
    let mut names: Vec<_> = all(mode, cx).into_iter().map(|t| t.name.clone()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    let theme = Theme::global(cx);
    let chosen = if mode.is_dark() {
        &theme.dark_theme
    } else {
        &theme.light_theme
    };
    (names, chosen.name.clone())
}

/// The themes for `mode`: the registry's, then the bundled ones whose names it lacks.
fn all(mode: ThemeMode, cx: &App) -> Vec<Rc<ThemeConfig>> {
    let registered = ThemeRegistry::global(cx).themes();
    let bundled = cx.global::<Bundled>().0.iter();
    registered
        .values()
        .chain(bundled.filter(|t| !registered.contains_key(&t.name)))
        .filter(|t| t.mode == mode)
        .cloned()
        .collect()
}

fn apply(window: Option<&Window>, cx: &mut App) {
    let appearance = current(cx).clone();
    let find = |name: &Option<String>, mode: ThemeMode| {
        let chosen = all(mode, cx)
            .into_iter()
            .find(|t| Some(t.name.as_ref()) == name.as_deref());
        chosen.unwrap_or_else(|| ThemeRegistry::global(cx).default_themes()[&mode].clone())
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
    let config = if mode.is_dark() { &dark } else { &light };
    let lacks_syntax = config.highlight.is_none();
    let default = cx.global::<CodeDefault>();
    let code_family = (appearance.code_font.clone().map(SharedString::from))
        .or_else(|| config.mono_font_family.clone())
        .unwrap_or_else(|| default.0.clone());
    let code_size = (appearance.code_size.map(clamp))
        .or(config.mono_font_size)
        .map_or(default.1, px);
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
    }
    cx.set_global(NoteFont {
        family: appearance.note_font.map(SharedString::from),
        size: appearance.note_size.map(|s| px(clamp(s))),
    });
    // Refreshes every window, for the note font too.
    Theme::update(cx, |theme| {
        theme.mono_font_family = code_family;
        theme.mono_font_size = code_size;
    });
}

fn clamp(size: f32) -> f32 {
    size.clamp(*SIZES.start(), *SIZES.end())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Appearance, BUNDLED, FILE, Mode};
    use gpui_kit::component::{ThemeConfigColors, ThemeMode, ThemeSet};
    use gpui_kit::{component::Theme, px};
    use katib_editor::NoteFont;

    #[gpui_kit::test]
    fn each_mode_lists_its_themes(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init_in(None, cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let light = super::themes(ThemeMode::Light, cx);
            let dark = super::themes(ThemeMode::Dark, cx);
            assert_eq!(light.0, ["Default Light", "Paper"]);
            assert_eq!(dark.0, ["Default Dark", "Ink", "Slate"]);
        });
    }

    #[gpui_kit::test]
    fn a_bundled_theme_applies(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init_in(None, cx);
            let chosen = Appearance {
                mode: Mode::Dark,
                light: Some("Paper".into()),
                dark: Some("Ink".into()),
                ..Appearance::default()
            };
            cx.set_global(chosen);
            super::apply(None, cx);
            let theme = gpui_kit::component::Theme::global(cx);
            assert!(theme.mode.is_dark());
            assert_eq!(theme.dark_theme.name, "Ink");
            assert_eq!(theme.light_theme.name, "Paper");
        });
    }

    #[gpui_kit::test]
    fn fonts_apply_and_unset_returns_to_the_default(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init_in(None, cx);
            let default = Theme::global(cx).mono_font_family.clone();
            let chosen = Appearance {
                note_font: Some("Georgia".into()),
                note_size: Some(18.),
                code_font: Some("Courier".into()),
                code_size: Some(100.),
                ..Appearance::default()
            };
            cx.set_global(chosen);
            super::apply(None, cx);
            let note = cx.global::<NoteFont>();
            assert_eq!(note.family.as_deref(), Some("Georgia"));
            assert_eq!(note.size, Some(px(18.)));
            let theme = Theme::global(cx);
            assert_eq!(theme.mono_font_family, "Courier");
            // Clamped: a hand-edited file cannot make text unreadable.
            assert_eq!(theme.mono_font_size, px(32.));

            cx.set_global(Appearance::default());
            super::apply(None, cx);
            assert_eq!(cx.global::<NoteFont>(), &NoteFont::default());
            assert_eq!(Theme::global(cx).mono_font_family, default);
        });
    }

    #[test]
    fn the_choice_round_trips() {
        let dir = crate::test_dir("appearance");
        assert_eq!(Appearance::load(&dir), Appearance::default());
        let chosen = Appearance {
            mode: Mode::Dark,
            light: Some("Paper".into()),
            note_font: Some("Georgia".into()),
            code_size: Some(14.),
            ..Appearance::default()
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
