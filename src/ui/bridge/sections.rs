//! Settings → Vertical, Edit and Cuts & Subtitles: each section's own settings.

use slint::Color;

use super::*;
use crate::domain::fonts::{ArabicFont, Face, Fonts, LatinFont};
use crate::domain::settings::{EditSettings, StudioSettings, SubtitleSettings};
use crate::domain::{CamCorners, CaptionBackground, Settings};
use crate::ui::generated::FontView;

fn font_view(face: &Face) -> FontView {
    FontView {
        name: face.name.into(),
        family: face.family.into(),
        em: (1.0 / face.letter) as f32,
    }
}

fn index_of<T: PartialEq>(all: &[T], value: T) -> i32 {
    all.iter().position(|v| *v == value).unwrap_or(0) as i32
}

/// The fonts at `latin` and `arabic` of the lists the window shows.
fn fonts(latin: i32, arabic: i32) -> Fonts {
    let pick = |index: i32| usize::try_from(index).ok();
    Fonts {
        latin: pick(latin)
            .and_then(|i| LatinFont::ALL.get(i).copied())
            .unwrap_or_default(),
        arabic: pick(arabic)
            .and_then(|i| ArabicFont::ALL.get(i).copied())
            .unwrap_or_default(),
    }
}

fn background(index: i32) -> CaptionBackground {
    usize::try_from(index)
        .ok()
        .and_then(|i| CaptionBackground::ALL.get(i).copied())
        .unwrap_or_default()
}

pub(super) fn rgb(color: Color) -> u32 {
    (u32::from(color.red()) << 16) | (u32::from(color.green()) << 8) | u32::from(color.blue())
}

pub(super) fn color(rgb: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | (rgb & 0xff_ffff))
}

/// `#RRGGBB` or `#RGB`, the `#` optional.
fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            let (r, g, b) = ((short >> 8) & 0xf, (short >> 4) & 0xf, short & 0xf);
            Some(((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11))
        }
        _ => None,
    }
}

fn hex(rgb: u32) -> String {
    format!("#{rgb:06X}")
}

/// How subtitles look, in a few words: "Dark box · Anton, Cairo".
fn look_text(subtitles: &SubtitleSettings) -> String {
    let background = match subtitles.background {
        CaptionBackground::None => "Outlined",
        CaptionBackground::Dark => "Dark box",
        CaptionBackground::Light => "Light box",
    };
    let [latin, arabic] = subtitles.fonts.faces();
    let color = match subtitles.text_color {
        Some(rgb) => format!(" · {} letters", hex(rgb)),
        None => String::new(),
    };
    format!("{background}{color} · {}, {}", latin.name, arabic.name)
}

impl Bridge {
    pub(super) fn connect_sections(self: &Rc<Self>, window: &AppWindow) {
        let state = window.global::<UiState>();
        let views = |faces: Vec<&Face>| {
            ModelRc::new(VecModel::from(
                faces.into_iter().map(font_view).collect::<Vec<_>>(),
            ))
        };
        state.set_latin_fonts(views(LatinFont::ALL.iter().map(|f| f.face()).collect()));
        state.set_arabic_fonts(views(ArabicFont::ALL.iter().map(|f| f.face()).collect()));

        let bridge = self.clone();
        state.on_set_studio_rounded(move |rounded| {
            let corners = match rounded {
                true => CamCorners::Rounded,
                false => CamCorners::Sharp,
            };
            bridge.dispatch(Action::SetStudioSettings(StudioSettings { corners }));
        });

        let bridge = self.clone();
        state.on_set_edit_fonts(move |latin, arabic| {
            let edit = EditSettings {
                fonts: fonts(latin, arabic),
                ..bridge.settings(|s| s.edit)
            };
            bridge.dispatch(Action::SetEditSettings(edit));
        });

        let bridge = self.clone();
        state.on_set_edit_text_color(move |chosen| {
            let edit = EditSettings {
                text_color: rgb(chosen),
                ..bridge.settings(|s| s.edit)
            };
            bridge.dispatch(Action::SetEditSettings(edit));
        });

        let bridge = self.clone();
        state.on_set_edit_text_hex(move |text| {
            let Some(text_color) = parse_hex(&text) else {
                return false;
            };
            let edit = EditSettings {
                text_color,
                ..bridge.settings(|s| s.edit)
            };
            bridge.dispatch(Action::SetEditSettings(edit));
            true
        });

        let bridge = self.clone();
        state.on_set_subtitle_background(move |index| {
            let subtitles = SubtitleSettings {
                background: background(index),
                ..bridge.settings(|s| s.subtitles)
            };
            bridge.dispatch(Action::SetSubtitleSettings(subtitles));
        });

        let bridge = self.clone();
        state.on_set_subtitle_text_color(move |chosen| {
            let subtitles = SubtitleSettings {
                text_color: Some(rgb(chosen)),
                ..bridge.settings(|s| s.subtitles)
            };
            bridge.dispatch(Action::SetSubtitleSettings(subtitles));
        });

        let bridge = self.clone();
        state.on_set_subtitle_text_auto(move || {
            let subtitles = SubtitleSettings {
                text_color: None,
                ..bridge.settings(|s| s.subtitles)
            };
            bridge.dispatch(Action::SetSubtitleSettings(subtitles));
        });

        let bridge = self.clone();
        state.on_set_subtitle_text_hex(move |text| {
            let Some(rgb) = parse_hex(&text) else {
                return false;
            };
            let subtitles = SubtitleSettings {
                text_color: Some(rgb),
                ..bridge.settings(|s| s.subtitles)
            };
            bridge.dispatch(Action::SetSubtitleSettings(subtitles));
            true
        });

        let bridge = self.clone();
        state.on_set_subtitle_fonts(move |latin, arabic| {
            let subtitles = SubtitleSettings {
                fonts: fonts(latin, arabic),
                ..bridge.settings(|s| s.subtitles)
            };
            bridge.dispatch(Action::SetSubtitleSettings(subtitles));
        });
    }

    fn settings<R>(&self, look: impl FnOnce(&Settings) -> R) -> R {
        look(&self.controller.borrow().state().settings)
    }

    pub(super) fn sync_sections(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let settings = &controller.state().settings;
        let state = window.global::<UiState>();
        state.set_studio_rounded(settings.studio.corners == CamCorners::Rounded);
        state.set_edit_latin_font(index_of(LatinFont::ALL, settings.edit.fonts.latin));
        state.set_edit_arabic_font(index_of(ArabicFont::ALL, settings.edit.fonts.arabic));
        state.set_edit_text_color(color(settings.edit.text_color));
        state.set_edit_text_hex(hex(settings.edit.text_color).into());
        let background = settings.subtitles.background;
        state.set_subtitle_background(index_of(&CaptionBackground::ALL, background));
        state.set_subtitle_latin_font(index_of(LatinFont::ALL, settings.subtitles.fonts.latin));
        state.set_subtitle_arabic_font(index_of(ArabicFont::ALL, settings.subtitles.fonts.arabic));
        state.set_subtitle_look(crate::ui::i18n::tr(look_text(&settings.subtitles)));
        let text = settings.subtitles.text_color;
        state.set_subtitle_text_auto(text.is_none());
        // Shown in the samples: white, or dark on a light box, by itself.
        let shown = text.unwrap_or(match background {
            CaptionBackground::Light => 0x141414,
            _ => 0xFFFFFF,
        });
        state.set_subtitle_text_color(color(shown));
        state.set_subtitle_text_hex(text.map(hex).unwrap_or_default().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_read_back_as_shown() {
        assert_eq!(rgb(color(0xFFE52C)), 0xFFE52C);
        assert_eq!(parse_hex(" #ffe52c "), Some(0xFFE52C));
        assert_eq!(parse_hex("FFE52C"), Some(0xFFE52C));
        assert_eq!(parse_hex("#f0a"), Some(0xFF00AA));
        assert_eq!(parse_hex("#ffe52"), None);
        assert_eq!(parse_hex("#ggg"), None);
        assert_eq!(parse_hex("+12345"), None);
        assert_eq!(hex(0x00A0FF), "#00A0FF");
        let mut subtitles = SubtitleSettings {
            background: CaptionBackground::Dark,
            fonts: Fonts {
                latin: LatinFont::Anton,
                arabic: ArabicFont::Cairo,
            },
            text_color: None,
        };
        assert_eq!(look_text(&subtitles), "Dark box · Anton, Cairo");
        subtitles.text_color = Some(0xFFE52C);
        assert_eq!(
            look_text(&subtitles),
            "Dark box · #FFE52C letters · Anton, Cairo"
        );
        assert_eq!(
            fonts(3, 5),
            Fonts {
                latin: LatinFont::BebasNeue,
                arabic: ArabicFont::ElMessiri,
            }
        );
        // Past either end: the first.
        assert_eq!(fonts(-1, 99), Fonts::default());
        assert_eq!(background(2), CaptionBackground::Light);
        assert_eq!(background(7), CaptionBackground::None);
        let fonts = font_view(LatinFont::Montserrat.face());
        assert_eq!(fonts.family, "Montserrat ExtraBold");
        assert!((fonts.em - 1.0 / 0.7).abs() < 1e-6);
    }
}
