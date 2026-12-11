use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use gpui_kit::{
    App,
    component::theme::{Theme, ThemeMode},
    px, rgb,
};
use serde::Deserialize;

pub const DEFAULT_ID: &str = "aizumi";
const VS_DARK_ID: &str = "vs-dark-plus-2026";
const TOKYO_ID: &str = "tokyo-night";
const PURPLE_GUY_ID: &str = "purple-guy";
const TANGERINE_TIDE_ID: &str = "tangerine-tide";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub canvas: u32,
    pub panel: u32,
    pub surface: u32,
    pub selected: u32,
    pub border: u32,
    pub border_strong: u32,
    pub window_border: u32,
    pub text: u32,
    pub text_soft: u32,
    pub secondary: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_text: u32,
    pub highlight: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CategoryColors {
    pub rare: u32,
    pub unique: u32,
    pub magic: u32,
    pub currency: u32,
    pub gem: u32,
    pub divination: u32,
    pub prefix: u32,
    pub suffix: u32,
    pub implicit: u32,
    pub fractured: u32,
    pub crafted: u32,
    pub enchant: u32,
    pub rune: u32,
    pub pseudo: u32,
    pub equipment: u32,
    pub poe1: u32,
    pub poe2: u32,
    pub whisper: u32,
    pub live_search: u32,
    pub dict_item: u32,
    pub dict_mod: u32,
    pub dict_currency: u32,
}

impl Palette {
    pub fn categories(self) -> CategoryColors {
        // Keep category hues stable while borrowing a small amount of the theme's foreground.
        let color = |rgb| tint(rgb, self.text, 6);
        CategoryColors {
            rare: color(0xf3_d2_5b),
            unique: color(0xfc_a3_62),
            magic: color(0x8d_aa_ff),
            currency: color(0xea_c9_94),
            gem: color(0x6c_d5_bc),
            divination: color(0x9b_d6_ff),
            prefix: color(0x73_d6_99),
            suffix: color(0x74_b8_f6),
            implicit: color(0x61_d5_e5),
            fractured: color(0xd6_b0_5c),
            crafted: color(0xbf_d2_f5),
            enchant: color(0xbb_9a_f7),
            rune: color(0x5b_cf_be),
            pseudo: color(0xd9_b4_f5),
            equipment: color(0xb2_bd_cf),
            poe1: color(0xf0_a0_58),
            poe2: color(0x63_c2_f2),
            whisper: color(0x83_b4_ff),
            live_search: color(0x91_d5_90),
            dict_item: color(0xfc_a3_62),
            dict_mod: color(0x61_d5_e5),
            dict_currency: color(0xea_c9_94),
        }
    }

    pub fn selection_accent(self) -> u32 {
        if contrast(self.accent, self.canvas) >= 3. && contrast(self.accent, self.panel) >= 3. {
            return self.accent;
        }

        // Use the fallback that remains most visible across both overlay surfaces.
        let visibility = |color| contrast(color, self.canvas).min(contrast(color, self.panel));
        if visibility(0xff_ff_ff) >= visibility(0) {
            0xff_ff_ff
        } else {
            0
        }
    }
}

pub(crate) fn tint(background: u32, color: u32, percent: u32) -> u32 {
    let channel = |shift: u32| -> u32 {
        let base = (background >> shift) & 0xff;
        let overlay = (color >> shift) & 0xff;
        ((base * (100 - percent) + overlay * percent + 50) / 100) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub(crate) fn category_text(color: u32, background: u32) -> u32 {
    if contrast(color, background) >= 4.5 {
        return color;
    }
    let endpoint = readable_text(color, background);
    (5..100)
        .step_by(5)
        .map(|percent| tint(color, endpoint, percent))
        .find(|&shade| contrast(shade, background) >= 4.5)
        .unwrap_or(endpoint)
}

pub fn readable_text(color: u32, background: u32) -> u32 {
    if contrast(color, background) >= 4.5 {
        color
    } else if contrast(0xff_ff_ff, background) >= contrast(0, background) {
        0xff_ff_ff
    } else {
        0
    }
}

fn contrast(first: u32, second: u32) -> f64 {
    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((color >> shift) & 0xff) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    let first = luminance(first) + 0.05;
    let second = luminance(second) + 0.05;
    first.max(second) / first.min(second)
}

const AIZUMI: Palette = Palette {
    canvas: 0x0d_14_1e,
    panel: 0x15_1f_2c,
    surface: 0x1c_2a_3a,
    selected: 0x24_3d_4c,
    border: 0x28_38_4a,
    border_strong: 0x3c_50_64_u32,
    window_border: 0x4b_61_78,
    text: 0xf0_f5_fb,
    text_soft: 0xd1_de_ec,
    secondary: 0xa9_bd_d1,
    muted: 0x67_80_99,
    accent: 0x76_df_cc,
    accent_hover: 0x98_eb_dc,
    accent_text: 0x08_26_26,
    highlight: 0x8e_ce_ff,
    success: 0x77_d9_a0,
    warning: 0xff_c7_76,
    danger: 0xff_91_95,
};

const VS_DARK: Palette = Palette {
    canvas: 0x18_18_18,
    panel: 0x1f_1f_1f,
    surface: 0x25_25_26,
    selected: 0x2a_2d_2e,
    border: 0x2d_2d_30,
    border_strong: 0x3c_3c_3c,
    window_border: 0x4b_4b_52,
    text: 0xe5_e5_e5,
    text_soft: 0xcc_cc_cc,
    secondary: 0x9d_9d_9d,
    muted: 0x73_73_73,
    accent: 0x00_78_d4,
    accent_hover: 0x1a_8a_d4,
    accent_text: 0xff_ff_ff,
    highlight: 0x4f_c1_ff,
    success: 0x4e_c9_b0,
    warning: 0xd7_ba_7d,
    danger: 0xf4_87_71,
};

const TOKYO: Palette = Palette {
    canvas: 0x16_16_1e,
    panel: 0x1a_1b_26,
    surface: 0x24_28_3b,
    selected: 0x29_2e_42,
    border: 0x2f_35_49,
    border_strong: 0x41_48_68,
    window_border: 0x56_5f_89,
    text: 0xc0_ca_f5,
    text_soft: 0xc0_ca_f5,
    secondary: 0x9a_a5_ce,
    muted: 0x56_5f_89,
    accent: 0x7a_a2_f7,
    accent_hover: 0x89_b4_fa,
    accent_text: 0x15_16_1e,
    highlight: 0x7d_cf_ff,
    success: 0x9e_ce_6a,
    warning: 0xe0_af_68,
    danger: 0xf7_76_8e,
};

// Lavender hair, magenta-pink ear accents and a deep violet-navy outfit.
const PURPLE_GUY: Palette = Palette {
    canvas: 0x16_12_1f,
    panel: 0x1c_17_28,
    surface: 0x26_1f_36,
    selected: 0x2f_26_44,
    border: 0x33_2a_48,
    border_strong: 0x45_39_63,
    window_border: 0x5c_4b_85,
    text: 0xe9_e0_ff,
    text_soft: 0xd4_c8_f0,
    secondary: 0xa8_9b_cc,
    muted: 0x6e_62_91,
    accent: 0xb3_7c_ff,
    accent_hover: 0xc6_9a_ff,
    accent_text: 0x16_12_1f,
    highlight: 0xf0_8c_ff,
    success: 0x7f_e0_c2,
    warning: 0xf2_c4_7a,
    danger: 0xff_7a_a8,
};

// Deep Sailor Blue surfaces (#0F445C) lit by Tangerine Dream accents (#FF8449).
const TANGERINE_TIDE: Palette = Palette {
    canvas: 0x07_21_2d,
    panel: 0x0b_32_44,
    surface: 0x0f_44_5c,
    selected: 0x14_50_6b,
    border: 0x18_54_6e,
    border_strong: 0x24_6b_8a,
    window_border: 0x34_82_a3,
    text: 0xf2_f7_fa,
    text_soft: 0xd3_e3_ec,
    secondary: 0x9c_bd_d0,
    muted: 0x6a_91_a8,
    accent: 0xff_84_49,
    accent_hover: 0xff_9a_68,
    accent_text: 0x07_21_2d,
    highlight: 0xff_b0_85,
    success: 0x5f_d9_b0,
    warning: 0xf5_c8_69,
    danger: 0xff_6b_7a,
};

const BUILT_INS: [(&str, &str, Palette); 5] = [
    (DEFAULT_ID, "藍墨 · Aizumi", AIZUMI),
    (VS_DARK_ID, "VS Dark+ 2026", VS_DARK),
    (TOKYO_ID, "Tokyo Night", TOKYO),
    (PURPLE_GUY_ID, "Purple Guy", PURPLE_GUY),
    (TANGERINE_TIDE_ID, "Tangerine Tide", TANGERINE_TIDE),
];

pub const DEFAULT_FONT_FAMILY: &str = "Yu Gothic UI";
pub const JAPANESE_FONT_FAMILY: &str = "Noto Sans JP";
pub const DEFAULT_FONT_SIZE: u8 = 16;
pub const MIN_FONT_SIZE: u8 = 12;
pub const MAX_FONT_SIZE: u8 = 24;

#[derive(Debug, PartialEq)]
pub struct Appearance {
    pub palette: Palette,
    pub font_family: String,
    pub font_size: u8,
}

#[derive(Debug)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    pub palette: Palette,
    pub font_family: Option<String>,
    pub font_size: Option<u8>,
}

#[derive(Debug, Deserialize)]
struct ThemeFile {
    id: String,
    name: String,
    base: Option<String>,
    font_family: Option<String>,
    font_size: Option<u8>,
    colors: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct Themes {
    pub choices: Vec<ThemeChoice>,
    pub warnings: Vec<String>,
}

impl Themes {
    pub fn load(data_dir: Option<&Path>) -> Self {
        let mut themes = Self {
            choices: BUILT_INS
                .map(|(id, name, palette)| ThemeChoice {
                    id: id.into(),
                    name: name.into(),
                    palette,
                    font_family: None,
                    font_size: None,
                })
                .into(),
            warnings: Vec::new(),
        };
        if let Some(data_dir) = data_dir {
            themes.scan(&themes_directory(data_dir));
        }
        themes
    }

    fn scan(&mut self, directory: &Path) {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                self.warnings.push(format!("themes/ · {error}"));
                return;
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => {
                    let path = entry.path();
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    {
                        paths.push(path);
                    }
                }
                Err(error) => self.warnings.push(format!("themes/ · {error}")),
            }
        }
        paths.sort();
        for path in paths {
            let parsed = fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|json| parse(&json));
            let error = match parsed {
                Ok(choice) if self.find(&choice.id).is_none() => {
                    self.choices.push(choice);
                    continue;
                }
                Ok(choice) => format!("duplicate theme id · {}", choice.id),
                Err(error) => error,
            };
            if let Some(name) = path.file_name() {
                self.warnings
                    .push(format!("themes/{} · {error}", name.to_string_lossy()));
            }
        }
    }

    pub fn find(&self, id: &str) -> Option<&ThemeChoice> {
        self.choices.iter().find(|choice| choice.id == id)
    }

    pub fn palette(&self, id: &str) -> Palette {
        self.find(id).map_or(AIZUMI, |choice| choice.palette)
    }
}

fn parse(json: &str) -> Result<ThemeChoice, String> {
    let file: ThemeFile = serde_json::from_str(json).map_err(|error| error.to_string())?;
    if file.id.is_empty()
        || !file
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid theme id".into());
    }
    if file.name.trim().is_empty() {
        return Err("empty theme name".into());
    }
    let font_family = file.font_family.as_deref().map(str::trim);
    if font_family == Some("") {
        return Err("empty font_family".into());
    }
    if file
        .font_size
        .is_some_and(|size| !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size))
    {
        return Err(format!(
            "font_size must be between {MIN_FONT_SIZE} and {MAX_FONT_SIZE}"
        ));
    }
    // Files written before Aizumi could omit the base to inherit VS Dark.
    let base = file.base.as_deref().unwrap_or(VS_DARK_ID);
    let mut palette = BUILT_INS
        .iter()
        .find_map(|(id, _, palette)| (*id == base).then_some(*palette))
        .ok_or_else(|| format!("unknown base theme · {base}"))?;
    let mut window_border = None;
    let mut border_strong = None;
    for (key, value) in file.colors {
        let color = value
            .strip_prefix('#')
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .ok_or_else(|| format!("expected #RRGGBB for {key}"))?;
        match key.as_str() {
            "canvas" => palette.canvas = color,
            "panel" => palette.panel = color,
            "surface" => palette.surface = color,
            "selected" => palette.selected = color,
            "border" => palette.border = color,
            "border_strong" => border_strong = Some(color),
            "window_border" => window_border = Some(color),
            "text" => palette.text = color,
            "text_soft" => palette.text_soft = color,
            "secondary" => palette.secondary = color,
            "muted" => palette.muted = color,
            "accent" => palette.accent = color,
            "accent_hover" => palette.accent_hover = color,
            "accent_text" => palette.accent_text = color,
            "highlight" => palette.highlight = color,
            "success" => palette.success = color,
            "warning" => palette.warning = color,
            "danger" => palette.danger = color,
            _ => return Err(format!("unknown color · {key}")),
        }
    }
    palette.window_border = window_border
        .or(border_strong)
        .unwrap_or(palette.window_border);
    palette.border_strong = border_strong.unwrap_or(palette.border_strong);
    Ok(ThemeChoice {
        id: file.id,
        name: file.name,
        palette,
        font_family: font_family.map(str::to_owned),
        font_size: file.font_size,
    })
}

pub fn themes_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("themes")
}

pub struct ThemeTemplate {
    directory: PathBuf,
    pub name: String,
    id: String,
}

impl ThemeTemplate {
    pub fn next(data_dir: &Path, themes: &Themes) -> io::Result<Self> {
        let directory = themes_directory(data_dir);
        let filenames = match fs::read_dir(&directory) {
            Ok(entries) => entries
                .map(|entry| Ok(entry?.file_name().to_string_lossy().to_ascii_lowercase()))
                .collect::<io::Result<BTreeSet<_>>>()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        for number in 1..=u64::MAX {
            let id = format!("custom-{number}");
            let filename = format!("{id}.json");
            if !filenames.contains(&filename) && themes.find(&id).is_none() {
                return Ok(Self {
                    directory,
                    name: format!("Custom {number}"),
                    id,
                });
            }
        }
        Err(io::Error::other("No custom theme number available"))
    }

    pub fn filename(&self) -> String {
        format!("{}.json", self.id)
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join(self.filename())
    }

    pub fn write(&self) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let json = TEMPLATE
            .replace("custom-example", &self.id)
            .replace("Custom Example", &self.name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path())?;
        file.write_all(json.as_bytes())
    }
}

const TEMPLATE: &str = r##"{
  "id": "custom-example",
  "name": "Custom Example",
  "base": "vs-dark-plus-2026",
  "colors": {
    "canvas": "#181818",
    "panel": "#1F1F1F",
    "surface": "#252526",
    "selected": "#2A2D2E",
    "border": "#2D2D30",
    "border_strong": "#3C3C3C",
    "window_border": "#4B4B52",
    "text": "#E5E5E5",
    "text_soft": "#CCCCCC",
    "secondary": "#9D9D9D",
    "muted": "#737373",
    "accent": "#0078D4",
    "accent_hover": "#1A8AD4",
    "accent_text": "#FFFFFF",
    "highlight": "#4FC1FF",
    "success": "#4EC9B0",
    "warning": "#D7BA7D",
    "danger": "#F48771"
  }
}
"##;

pub fn apply(appearance: &Appearance, cx: &mut App) {
    let palette = appearance.palette;
    if !Theme::global(cx).is_dark() {
        Theme::change(ThemeMode::Dark, None, cx);
    }
    Theme::update(cx, |theme| {
        theme.font_family = appearance.font_family.clone().into();
        theme.font_size = px(f32::from(appearance.font_size));
        theme.mono_font_size = px(f32::from(appearance.font_size) * (13. / 16.));
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        theme.shadow = false;

        let canvas = rgb(palette.canvas).into();
        let surface = rgb(palette.surface).into();
        let selected = rgb(palette.selected).into();
        let line = rgb(palette.border).into();
        let strong = rgb(palette.border_strong).into();
        let text = rgb(palette.text).into();
        let soft = rgb(palette.text_soft).into();
        let secondary = rgb(category_text(palette.secondary, palette.surface)).into();
        let highlight = rgb(palette.highlight).into();
        let accent = rgb(palette.accent).into();
        let hover = rgb(palette.accent_hover).into();
        let accent_text = rgb(readable_text(palette.accent_text, palette.accent)).into();
        let colors = &mut theme.colors;

        colors.background = rgb(palette.panel).into();
        colors.foreground = text;
        colors.border = line;
        colors.input = strong;
        colors.ring = highlight;
        colors.caret = highlight;
        colors.selection = accent;
        colors.primary = accent;
        colors.primary_hover = hover;
        colors.primary_active = accent;
        colors.primary_foreground = accent_text;
        colors.secondary = surface;
        colors.secondary_hover = selected;
        colors.secondary_active = selected;
        colors.secondary_foreground = soft;
        colors.accent = selected;
        colors.accent_foreground = highlight;
        colors.muted = surface;
        // Placeholder and contextual text stay legible on the elevated surface.
        colors.muted_foreground = secondary;
        colors.popover = surface;
        colors.popover_foreground = text;
        colors.link = highlight;
        colors.link_hover = text;
        colors.list = colors.background;
        colors.list_even = colors.background;
        colors.list_head = canvas;
        colors.list_hover = selected;
        colors.list_active = selected;
        colors.list_active_border = strong;
        colors.list_highlight_foreground = highlight;
        colors.scrollbar = colors.background;
        colors.scrollbar_thumb = rgb(palette.muted).into();
        colors.scrollbar_thumb_hover = secondary;
        colors.button = surface;
        colors.button_hover = selected;
        colors.button_active = selected;
        colors.button_foreground = soft;
        let button_accent = palette.selection_accent();
        let button_foreground = readable_text(palette.accent_text, button_accent);
        colors.button_primary = rgb(button_accent).into();
        colors.button_primary_hover = if button_accent == palette.accent
            && contrast(button_foreground, palette.accent_hover) >= 4.5
        {
            hover
        } else {
            colors.button_primary
        };
        colors.button_primary_active = colors.button_primary;
        colors.button_primary_foreground = rgb(button_foreground).into();
        colors.button_secondary = surface;
        colors.button_secondary_hover = selected;
        colors.button_secondary_active = selected;
        colors.button_secondary_foreground = soft;
        colors.success = rgb(palette.success).into();
        colors.warning = rgb(palette.warning).into();
        colors.danger = rgb(palette.danger).into();
        colors.button_danger = colors.danger;
        colors.button_danger_hover = rgb(tint(palette.danger, 0xff_ff_ff, 10)).into();
        colors.button_danger_active = colors.danger;
        colors.button_danger_foreground = rgb(readable_text(palette.canvas, palette.danger)).into();
        colors.success_foreground = canvas;
        colors.warning_foreground = canvas;
        colors.danger_foreground = canvas;
        colors.title_bar = canvas;
        colors.title_bar_border = line;
        colors.status_bar = canvas;
        colors.status_bar_border = line;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aizumi_is_available_without_recoloring_legacy_custom_themes() -> Result<(), String> {
        let themes = Themes::load(None);
        assert_eq!(
            themes.find(DEFAULT_ID).map(|theme| theme.palette),
            Some(AIZUMI)
        );
        assert_eq!(themes.palette("vs-dark-plus-2026"), VS_DARK);
        let legacy = parse(r#"{"id":"legacy","name":"Legacy","colors":{}}"#)?;
        assert_eq!(legacy.palette, VS_DARK);
        let custom = parse(r#"{"id":"custom","name":"Custom","base":"aizumi","colors":{}}"#)?;
        assert_eq!(custom.palette, AIZUMI);
        Ok(())
    }

    #[test]
    fn navigation_and_guide_text_are_readable_in_every_builtin_theme() {
        for (_, name, palette) in BUILT_INS {
            let secondary = category_text(palette.secondary, palette.surface);
            let active = category_text(palette.accent, palette.panel);
            let icon_background = tint(palette.panel, palette.accent, 12);
            let icon = category_text(palette.accent, icon_background);
            for background in [palette.canvas, palette.panel, palette.surface] {
                assert!(contrast(secondary, background) >= 4.5, "{name}");
            }
            assert!(contrast(active, palette.panel) >= 4.5, "{name}");
            assert!(contrast(icon, icon_background) >= 4.5, "{name}");
        }
    }

    #[test]
    fn tangerine_tide_replaces_poe_style() -> Result<(), String> {
        let themes = Themes::load(None);
        let choice = themes.find("tangerine-tide").expect("built-in theme");
        assert_eq!(choice.name, "Tangerine Tide");
        assert_eq!(choice.palette, TANGERINE_TIDE);
        assert!(themes.find("poe-style").is_none());
        let custom =
            parse(r#"{"id":"custom","name":"Custom","base":"tangerine-tide","colors":{}}"#)?;
        assert_eq!(custom.palette, TANGERINE_TIDE);
        assert!(
            parse(r#"{"id":"custom","name":"Custom","base":"poe-style","colors":{}}"#).is_err()
        );
        Ok(())
    }

    #[test]
    fn custom_theme_typography_is_optional_and_validated() -> Result<(), String> {
        let legacy = parse(TEMPLATE)?;
        assert_eq!(legacy.font_family, None);
        assert_eq!(legacy.font_size, None);

        let theme = |typography: &str| {
            parse(&format!(
                r#"{{"id":"fonts","name":"Fonts","colors":{{}},{typography}}}"#
            ))
        };
        let custom = theme(r#""font_family":" Meiryo UI ","font_size":20"#)?;
        assert_eq!(custom.font_family.as_deref(), Some("Meiryo UI"));
        assert_eq!(custom.font_size, Some(20));
        assert!(theme(r#""font_family":"  ""#).is_err());
        assert!(theme(r#""font_size":11"#).is_err());
        assert!(theme(r#""font_size":25"#).is_err());
        Ok(())
    }
    use crate::settings::tests::TestDirectory;

    #[test]
    fn danger_button_is_readable_and_distinct_in_all_builtin_themes() {
        for (_, _, palette) in BUILT_INS {
            let foreground = readable_text(palette.canvas, palette.danger);
            for fill in [palette.danger, tint(palette.danger, 0xff_ff_ff, 10)] {
                assert!(contrast(foreground, fill) >= 4.5);
                assert!(contrast(fill, palette.panel) >= 3.);
                assert!(contrast(fill, palette.surface) >= 3.);
            }
        }
    }

    #[test]
    fn category_colors_remain_distinct_and_readable_in_all_builtin_themes() {
        for (_, _, palette) in BUILT_INS {
            let c = palette.categories();
            for group in [
                &[c.rare, c.unique, c.magic, c.currency, c.gem, c.divination][..],
                &[c.poe1, c.poe2],
                &[
                    c.prefix,
                    c.suffix,
                    c.implicit,
                    c.fractured,
                    c.crafted,
                    c.enchant,
                    c.rune,
                    c.pseudo,
                    c.equipment,
                ],
                &[
                    c.whisper,
                    c.live_search,
                    c.dict_item,
                    c.dict_mod,
                    c.dict_currency,
                ],
            ] {
                let mut text_colors = BTreeSet::new();
                for &color in group {
                    assert_ne!(color, palette.warning);
                    assert_ne!(color, palette.danger);
                    let background = tint(palette.panel, color, 12);
                    let foreground = category_text(color, background);
                    assert!(contrast(foreground, background) >= 4.5);
                    assert!(text_colors.insert(foreground));
                }
            }
        }
    }

    #[test]
    fn category_colors_work_with_legacy_theme_files_and_light_overrides() -> Result<(), String> {
        let legacy = parse(TEMPLATE)?.palette;
        assert_eq!(legacy, VS_DARK);
        assert_eq!(legacy.categories(), VS_DARK.categories());
        let custom = parse(&TEMPLATE.replace("#1F1F1F", "#EEEEEE"))?.palette;
        let color = custom.categories().unique;
        let background = tint(custom.panel, color, 12);
        let foreground = category_text(color, background);
        assert!(contrast(foreground, background) >= 4.5);
        assert_ne!(foreground, 0);
        Ok(())
    }

    #[test]
    fn selection_colors_keep_builtin_accents_and_correct_low_contrast_custom_colors() {
        for (_, _, palette) in BUILT_INS {
            assert_eq!(palette.selection_accent(), palette.accent);
            assert_eq!(
                readable_text(palette.accent_text, palette.accent),
                palette.accent_text
            );
        }

        let custom = Palette {
            accent: VS_DARK.canvas,
            ..VS_DARK
        };
        let accent = custom.selection_accent();
        assert!(contrast(accent, custom.canvas) >= 3.);
        assert!(contrast(accent, custom.panel) >= 3.);
        assert!(contrast(readable_text(custom.accent_text, accent), accent) >= 4.5);
    }

    #[test]
    fn custom_colors_override_the_selected_base() -> Result<(), String> {
        let custom = parse(
            r##"{"id":"my-theme","name":"Example","base":"tokyo-night","colors":{"accent":"#12aBcD"}}"##,
        )?;
        assert_eq!(
            custom.palette,
            Palette {
                accent: 0x12_ab_cd,
                ..TOKYO
            }
        );
        assert_eq!(parse(TEMPLATE)?.palette, VS_DARK);
        assert!(parse(r##"{"id":"bad","name":"Bad","colors":{"accent":"#1234"}}"##).is_err());
        assert!(parse(r#"{"id":"bad","name":"Bad","base":"missing","colors":{}}"#).is_err());
        Ok(())
    }

    #[test]
    fn resolves_custom_window_border_in_priority_order() -> Result<(), String> {
        let parse_border = |colors: &str| {
            parse(&format!(
                r#"{{"id":"custom","name":"Custom","base":"tokyo-night","colors":{{{colors}}}}}"#
            ))
            .map(|choice| choice.palette.window_border)
        };
        assert_eq!(parse_border("")?, 0x56_5f_89);
        assert_eq!(parse_border(r##""border_strong":"#123456""##)?, 0x12_34_56);
        assert_eq!(
            parse_border(r##""border_strong":"#123456","window_border":"#789ABC""##)?,
            0x78_9a_bc
        );
        assert!(parse_border(r##""window_border":"#123""##).is_err());
        Ok(())
    }

    #[test]
    fn scans_custom_themes_and_skips_corruption_and_duplicate_ids() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        fs::create_dir(themes_directory(&directory.0))?;
        fs::write(directory.0.join("themes/custom-example.json"), TEMPLATE)?;
        fs::write(directory.0.join("themes/broken.json"), "{")?;
        fs::write(
            directory.0.join("themes/duplicate.json"),
            TEMPLATE.replace("custom-example", DEFAULT_ID),
        )?;
        let themes = Themes::load(Some(&directory.0));
        assert_eq!(themes.choices.len(), Themes::load(None).choices.len() + 1);
        assert_eq!(themes.warnings.len(), 2);
        assert_eq!(
            themes
                .find("custom-example")
                .map(|choice| choice.name.as_str()),
            Some("Custom Example")
        );
        assert_eq!(themes.palette("not-installed"), AIZUMI);
        Ok(())
    }

    #[test]
    fn plans_multiple_templates_without_overwriting_existing_filenames_or_ids() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let root = &directory.0;
        let themes_dir = themes_directory(root);
        let first = ThemeTemplate::next(root, &Themes::load(Some(root)))?;
        assert_eq!(first.filename(), "custom-1.json");
        assert!(!themes_dir.exists());
        first.write()?;
        assert_eq!(
            first.write().err().map(|error| error.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
        let second = ThemeTemplate::next(root, &Themes::load(Some(root)))?;
        assert_eq!(second.filename(), "custom-2.json");
        second.write()?;

        fs::write(themes_dir.join("custom-example.json"), TEMPLATE)?;
        fs::write(themes_dir.join("custom-3.json"), "occupied filename")?;
        fs::write(
            themes_dir.join("renamed.json"),
            TEMPLATE.replace("custom-example", "custom-4"),
        )?;
        let third = ThemeTemplate::next(root, &Themes::load(Some(root)))?;
        assert_eq!(third.filename(), "custom-5.json");
        third.write()?;

        let themes = Themes::load(Some(root));
        assert!(themes.find("custom-example").is_some());
        assert!(themes.find("custom-4").is_some());
        for (template, id, name) in [
            (first, "custom-1", "Custom 1"),
            (second, "custom-2", "Custom 2"),
            (third, "custom-5", "Custom 5"),
        ] {
            let json = fs::read_to_string(template.path())?;
            assert_eq!(
                json,
                TEMPLATE
                    .replace("custom-example", id)
                    .replace("Custom Example", name)
            );
            let theme = themes.find(id);
            assert_eq!(theme.map(|choice| choice.name.as_str()), Some(name));
            assert_eq!(theme.map(|choice| choice.palette), Some(VS_DARK));
        }
        assert_eq!(
            fs::read_to_string(themes_dir.join("custom-3.json"))?,
            "occupied filename"
        );
        Ok(())
    }
}
