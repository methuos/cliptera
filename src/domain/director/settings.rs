//! What the user chooses on the Speaker View page.

use serde::{Deserialize, Serialize};

/// The shape of the video that is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Vertical,
    Portrait,
    Square,
    Wide,
}

impl Shape {
    pub const ALL: [Self; 4] = [Self::Vertical, Self::Portrait, Self::Square, Self::Wide];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vertical => "9:16",
            Self::Portrait => "4:5",
            Self::Square => "1:1",
            Self::Wide => "16:9",
        }
    }

    /// With the shorter side of `short` pixels.
    pub fn size(self, short: u32) -> (u32, u32) {
        match self {
            Self::Vertical => (short, short / 9 * 16),
            Self::Portrait => (short, short / 4 * 5),
            Self::Square => (short, short),
            Self::Wide => (short / 9 * 16, short),
        }
    }

    /// Width over height.
    pub fn ratio(self) -> f32 {
        let (width, height) = self.size(720);
        width as f32 / height as f32
    }
}

/// How often the picture may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rhythm {
    Calm,
    #[default]
    Natural,
    Lively,
}

impl Rhythm {
    pub const ALL: [Self; 3] = [Self::Calm, Self::Natural, Self::Lively];

    /// The shortest shot, in seconds.
    pub fn shortest(self) -> f64 {
        match self {
            Self::Calm => 5.0,
            Self::Natural => 3.0,
            Self::Lively => 1.4,
        }
    }

    /// What a change has to be worth, in seconds of a better picture.
    pub fn price(self) -> f32 {
        match self {
            Self::Calm => 3.0,
            Self::Natural => 1.8,
            Self::Lively => 0.6,
        }
    }
}

/// How near the people are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Framing {
    Near,
    #[default]
    Medium,
    Far,
}

impl Framing {
    pub const ALL: [Self; 3] = [Self::Near, Self::Medium, Self::Far];

    /// The height of a face, as a share of the picture's.
    pub fn face(self) -> f32 {
        match self {
            Self::Near => 0.34,
            Self::Medium => 0.26,
            Self::Far => 0.19,
        }
    }
}

/// How much of the picture is kept, against how large the file gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    High,
    /// About half as large.
    Small,
}

impl Quality {
    pub const ALL: [Self; 2] = [Self::High, Self::Small];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectorSettings {
    pub shape: Shape,
    /// The shorter side of the video, in pixels.
    pub short: u32,
    /// Pictures a second; as the video if 0.
    pub rate: u32,
    pub quality: Quality,
    /// The picture follows who speaks. Off, it stays on the whole scene and
    /// only the cameras change.
    pub speakers: bool,
    /// People are framed. Off, whole pictures are shown.
    pub reframe: bool,
    /// Between shots of one camera the picture glides instead of cutting
    /// where little changes.
    pub smooth: bool,
    pub rhythm: Rhythm,
    pub framing: Framing,
    /// How long after someone starts to speak they are shown, in tenths of a
    /// second.
    pub delay: u8,
    /// How many people speak; counted if 0.
    pub people: u8,
    /// The voices are made as loud as videos usually are.
    pub even_sound: bool,
}

impl Default for DirectorSettings {
    fn default() -> Self {
        Self {
            shape: Shape::default(),
            short: 1080,
            rate: 0,
            quality: Quality::default(),
            speakers: true,
            reframe: true,
            smooth: true,
            rhythm: Rhythm::default(),
            framing: Framing::default(),
            delay: 1,
            people: 0,
            even_sound: false,
        }
    }
}

impl DirectorSettings {
    pub const SHORT: [u32; 3] = [720, 1080, 1440];
    pub const RATES: [u32; 5] = [0, 24, 25, 30, 60];
    pub const MOST_PEOPLE: u8 = 8;

    /// What was saved, with anything impossible put right.
    pub fn sound(mut self) -> Self {
        let usual = Self::default();
        if !Self::SHORT.contains(&self.short) {
            self.short = usual.short;
        }
        if !Self::RATES.contains(&self.rate) {
            self.rate = usual.rate;
        }
        self.delay = self.delay.min(10);
        self.people = self.people.min(Self::MOST_PEOPLE);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_can_be_encoded_and_has_its_shape() {
        for shape in Shape::ALL {
            for short in DirectorSettings::SHORT {
                let (width, height) = shape.size(short);
                assert!(width % 2 == 0 && height % 2 == 0, "{shape:?} {short}");
                assert_eq!(width.min(height), short);
            }
        }
        assert_eq!(Shape::default().size(1080), (1080, 1920));
    }

    #[test]
    fn settings_from_an_older_or_broken_file_still_work() {
        let read: DirectorSettings = serde_json::from_str(r#"{"short": 5, "rate": 999}"#).unwrap();
        assert_eq!(read.sound(), DirectorSettings::default());
    }
}
