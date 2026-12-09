//! The fonts Cliptera draws text on video with: popular reel and clip fonts,
//! built in. Text with Arabic letters is set in the Arabic font chosen,
//! other text in the English one.
//!
//! libass sizes type by each font's whole line, so the same size gives very
//! different letters from one font to the next. Sizes here are *type sizes*:
//! the letters of every font stand as tall as Almarai ExtraBold's at that
//! libass size, so changing the font keeps text the same size.

use serde::{Deserialize, Serialize};

/// A font built into Cliptera (assets/fonts).
#[derive(Debug, PartialEq)]
pub struct Face {
    /// What the Settings page calls it.
    pub name: &'static str,
    /// Its family name, the one libass and the window look it up by.
    pub family: &'static str,
    /// Its file in assets/fonts.
    pub file: &'static str,
    /// How tall libass makes its line, in ems (its Windows ascent and
    /// descent).
    pub line: f64,
    /// How tall its letters stand, in ems: H, or alef for Arabic fonts.
    pub letter: f64,
}

/// Almarai ExtraBold's letters per unit of libass size.
const LETTER: f64 = 0.716 / 1.561;

impl Face {
    /// The libass font size whose letters stand as tall as type `size`.
    pub fn ass_size(&self, size: f64) -> f64 {
        size * LETTER / self.letter * self.line
    }

    /// The em, the size a window draws text at, for type `size`.
    pub fn em(&self, size: f64) -> f64 {
        size * LETTER / self.letter
    }
}

macro_rules! fonts {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $face:expr),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub fn face(self) -> &'static Face {
                match self {
                    $(Self::$variant => &$face),+
                }
            }
        }
    };
}

fonts!(
    /// The font of English text, and any other without Arabic letters.
    LatinFont {
        #[default]
        Montserrat => Face {
            name: "Montserrat",
            family: "Montserrat ExtraBold",
            file: "Montserrat-ExtraBold.ttf",
            line: 1.562,
            letter: 0.700,
        },
        Poppins => Face {
            name: "Poppins",
            family: "Poppins ExtraBold",
            file: "Poppins-ExtraBold.ttf",
            line: 1.762,
            letter: 0.705,
        },
        TiktokSans => Face {
            name: "TikTok Sans",
            family: "TikTok Sans ExtraBold",
            file: "TikTokSans-ExtraBold.ttf",
            line: 1.360,
            letter: 0.705,
        },
        BebasNeue => Face {
            name: "Bebas Neue",
            family: "Bebas Neue",
            file: "BebasNeue-Regular.ttf",
            line: 1.300,
            letter: 0.700,
        },
        Anton => Face {
            name: "Anton",
            family: "Anton",
            file: "Anton-Regular.ttf",
            line: 1.733,
            letter: 0.859,
        },
        LuckiestGuy => Face {
            name: "Luckiest Guy",
            family: "Luckiest Guy",
            file: "LuckiestGuy-Regular.ttf",
            line: 1.226,
            letter: 0.702,
        },
    }
);

fonts!(
    /// The font of text with Arabic letters. Each also has Latin letters, for
    /// English words in an Arabic sentence.
    ArabicFont {
        #[default]
        Almarai => Face {
            name: "Almarai",
            family: "Almarai ExtraBold",
            file: "Almarai-ExtraBold.ttf",
            line: 1.561,
            letter: 0.716,
        },
        Cairo => Face {
            name: "Cairo",
            family: "Cairo ExtraBold",
            file: "Cairo-ExtraBold.ttf",
            line: 1.883,
            letter: 0.703,
        },
        Tajawal => Face {
            name: "Tajawal",
            family: "Tajawal ExtraBold",
            file: "Tajawal-ExtraBold.ttf",
            line: 1.476,
            letter: 0.645,
        },
        Changa => Face {
            name: "Changa",
            family: "Changa ExtraBold",
            file: "Changa-ExtraBold.ttf",
            line: 2.048,
            letter: 0.630,
        },
        Lalezar => Face {
            name: "Lalezar",
            family: "Lalezar",
            file: "Lalezar-Regular.ttf",
            line: 1.567,
            letter: 0.566,
        },
        ElMessiri => Face {
            name: "El Messiri",
            family: "El Messiri Bold",
            file: "ElMessiri-Bold.ttf",
            line: 1.563,
            letter: 0.660,
        },
        /// Ruqaa calligraphy.
        ArefRuqaa => Face {
            name: "Aref Ruqaa",
            family: "Aref Ruqaa Bold",
            file: "ArefRuqaa-Bold.ttf",
            line: 1.660,
            letter: 0.688,
        },
        /// Classic Naskh, as books are set.
        Amiri => Face {
            name: "Amiri",
            family: "Amiri Bold",
            file: "Amiri-Bold.ttf",
            line: 2.760,
            letter: 0.735,
        },
        /// Geometric Kufi.
        ReemKufi => Face {
            name: "Reem Kufi",
            family: "Reem Kufi Bold",
            file: "ReemKufi-Bold.ttf",
            line: 1.800,
            letter: 0.800,
        },
        /// Round and friendly.
        Lemonada => Face {
            name: "Lemonada",
            family: "Lemonada Bold",
            file: "Lemonada-Bold.ttf",
            line: 1.997,
            letter: 0.775,
        },
        /// Heavy and round.
        BalooBhaijaan => Face {
            name: "Baloo Bhaijaan",
            family: "Baloo Bhaijaan 2 ExtraBold",
            file: "BalooBhaijaan2-ExtraBold.ttf",
            line: 1.712,
            letter: 0.678,
        },
        /// Bold display letters.
        Rakkas => Face {
            name: "Rakkas",
            family: "Rakkas",
            file: "Rakkas-Regular.ttf",
            line: 1.491,
            letter: 0.594,
        },
    }
);

/// The two fonts text is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fonts {
    pub latin: LatinFont,
    pub arabic: ArabicFont,
}

impl Fonts {
    /// The font `text` is set in: the Arabic one if it has Arabic letters.
    pub fn face_for(self, text: &str) -> &'static Face {
        match has_arabic(text) {
            true => self.arabic.face(),
            false => self.latin.face(),
        }
    }

    /// Both, the English one first.
    pub fn faces(self) -> [&'static Face; 2] {
        [self.latin.face(), self.arabic.face()]
    }
}

/// Whether `text` has a letter of the Arabic script.
pub fn has_arabic(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c,
            '\u{0620}'..='\u{064A}'
            | '\u{066E}'..='\u{06D3}'
            | '\u{06FA}'..='\u{06FC}'
            | '\u{0750}'..='\u{077F}'
            | '\u{08A0}'..='\u{08C9}'
            | '\u{FB50}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFC}')
    })
}

/// Every built-in font, for writing them where FFmpeg reads them.
pub fn all() -> impl Iterator<Item = &'static Face> {
    let latin = LatinFont::ALL.iter().map(|font| font.face());
    latin.chain(ArabicFont::ALL.iter().map(|font| font.face()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_font_draws_letters_as_tall_as_the_others() {
        for face in all() {
            let letters = face.ass_size(100.0) / face.line * face.letter;
            assert!((letters - 45.87).abs() < 0.05, "{}: {letters}", face.name);
            // The window's em gives the same letters.
            assert!((face.em(100.0) * face.letter - letters).abs() < 1e-9);
        }
        // Almarai is the measure: its sizes are libass's own.
        let almarai = ArabicFont::Almarai.face();
        assert!((almarai.ass_size(70.0) - 70.0).abs() < 0.01);
    }

    #[test]
    fn arabic_letters_choose_the_arabic_font() {
        let fonts = Fonts {
            latin: LatinFont::Anton,
            arabic: ArabicFont::Cairo,
        };
        assert_eq!(fonts.face_for("Make it viral"), LatinFont::Anton.face());
        assert_eq!(fonts.face_for("يلا نبلش"), ArabicFont::Cairo.face());
        assert_eq!(fonts.face_for("GG يا شباب"), ArabicFont::Cairo.face());
        // Arabic digits and punctuation alone are not Arabic text.
        assert_eq!(fonts.face_for("١٢٣ ؟"), LatinFont::Anton.face());
        assert_eq!(Fonts::default().faces()[1].family, "Almarai ExtraBold");
    }

    #[test]
    fn names_files_and_choices_are_distinct() {
        let mut families: Vec<&str> = all().map(|face| face.family).collect();
        let mut files: Vec<&str> = all().map(|face| face.file).collect();
        families.sort_unstable();
        families.dedup();
        files.sort_unstable();
        files.dedup();
        assert_eq!(families.len(), 18);
        assert_eq!(files.len(), 18);
        let json = serde_json::to_string(&Fonts {
            latin: LatinFont::TiktokSans,
            arabic: ArabicFont::ElMessiri,
        })
        .unwrap();
        assert_eq!(json, r#"{"latin":"tiktok_sans","arabic":"el_messiri"}"#);
        let back: Fonts = serde_json::from_str(r#"{"latin":"bebas_neue"}"#).unwrap();
        assert_eq!(back.arabic, ArabicFont::Almarai);
        let back: Fonts = serde_json::from_str(r#"{"arabic":"aref_ruqaa"}"#).unwrap();
        assert_eq!(back.arabic, ArabicFont::ArefRuqaa);
    }
}
