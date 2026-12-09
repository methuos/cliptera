//! The built-in fonts' files, written where FFmpeg's libass reads them.

use std::path::Path;

use crate::domain::fonts::{self, Face};

macro_rules! embed {
    ($($file:literal),+ $(,)?) => {
        /// The file `name` in assets/fonts.
        fn bytes(name: &str) -> Option<&'static [u8]> {
            match name {
                $($file => Some(include_bytes!(concat!("../../assets/fonts/", $file))),)+
                _ => None,
            }
        }
    };
}

embed!(
    "Montserrat-ExtraBold.ttf",
    "Poppins-ExtraBold.ttf",
    "TikTokSans-ExtraBold.ttf",
    "BebasNeue-Regular.ttf",
    "Anton-Regular.ttf",
    "LuckiestGuy-Regular.ttf",
    "Almarai-ExtraBold.ttf",
    "Cairo-ExtraBold.ttf",
    "Tajawal-ExtraBold.ttf",
    "Changa-ExtraBold.ttf",
    "Lalezar-Regular.ttf",
    "ElMessiri-Bold.ttf",
    "ArefRuqaa-Bold.ttf",
    "Amiri-Bold.ttf",
    "ReemKufi-Bold.ttf",
    "Lemonada-Bold.ttf",
    "BalooBhaijaan2-ExtraBold.ttf",
    "Rakkas-Regular.ttf",
);

/// Writes the files of `faces` into `dir`, FFmpeg's `fontsdir`. FFmpeg
/// reads every file there, so the folder should hold nothing else of note.
pub fn write(dir: &Path, faces: &[&Face]) -> std::io::Result<()> {
    for face in faces {
        let data = bytes(face.file).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("No built-in font {}", face.file),
            )
        })?;
        std::fs::write(dir.join(face.file), data)?;
    }
    Ok(())
}

/// Every built-in font, as [`write`] writes them.
pub fn write_all(dir: &Path) -> std::io::Result<()> {
    let faces: Vec<&Face> = fonts::all().collect();
    write(dir, &faces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_font_is_built_in() {
        for face in fonts::all() {
            let data = bytes(face.file).unwrap_or_else(|| panic!("{}", face.file));
            // TrueType.
            assert_eq!(&data[..4], &[0, 1, 0, 0], "{}", face.file);
        }
        let dir = tempfile::tempdir().unwrap();
        write_all(dir.path()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 18);
    }
}
