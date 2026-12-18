//! A video's frames on the graphics card. Slint makes a new texture for every
//! new picture, which for a video is a third of the work of drawing the
//! window. Here a few textures are kept and filled again instead.
//!
//! A frame waits in the next texture's place until the window is drawn: only
//! then may OpenGL be used. Where the window isn't drawn with OpenGL, frames
//! stay ordinary pictures.

use std::cell::RefCell;
use std::ffi::{c_void, CStr};
use std::num::NonZeroU32;

use slint::{BorrowedOpenGLTextureBuilder, GraphicsAPI, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::services::playback::VideoFrame;

/// One is shown and one may still be read by the card while the next is
/// filled.
const KEPT: usize = 3;

/// Which video the frames are of; each has its own textures.
#[derive(Debug, Clone, Copy)]
pub enum Video {
    Source,
    Edit,
}

const VIDEOS: usize = 2;

const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE_BINDING_2D: u32 = 0x8069;
const PIXEL_UNPACK_BUFFER: u32 = 0x88EC;
const PIXEL_UNPACK_BUFFER_BINDING: u32 = 0x88EF;
const UNPACK_ALIGNMENT: u32 = 0x0CF5;
const UNPACK_ROW_LENGTH: u32 = 0x0CF2;
const UNPACK_SKIP_ROWS: u32 = 0x0CF3;
const UNPACK_SKIP_PIXELS: u32 = 0x0CF4;
const TEXTURE_MAG_FILTER: u32 = 0x2800;
const TEXTURE_MIN_FILTER: u32 = 0x2801;
const TEXTURE_WRAP_S: u32 = 0x2802;
const TEXTURE_WRAP_T: u32 = 0x2803;
const LINEAR: i32 = 0x2601;
const CLAMP_TO_EDGE: i32 = 0x812F;
const RGBA: u32 = 0x1908;
const RGBA8: i32 = 0x8058;
const UNSIGNED_BYTE: u32 = 0x1401;

type TexImage = unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
type TexSubImage = unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);

/// The few OpenGL functions this needs.
struct Gl {
    gen_textures: unsafe extern "system" fn(i32, *mut u32),
    delete_textures: unsafe extern "system" fn(i32, *const u32),
    bind_texture: unsafe extern "system" fn(u32, u32),
    bind_buffer: unsafe extern "system" fn(u32, u32),
    tex_parameter: unsafe extern "system" fn(u32, u32, i32),
    pixel_store: unsafe extern "system" fn(u32, i32),
    get_integer: unsafe extern "system" fn(u32, *mut i32),
    tex_image: TexImage,
    tex_sub_image: TexSubImage,
}

impl Gl {
    /// `None` if the driver lacks one of them.
    // Each is turned into its field's type.
    #[allow(clippy::missing_transmute_annotations)]
    fn load(find: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        macro_rules! function {
            ($name:literal) => {{
                let found = find($name);
                if found.is_null() {
                    return None;
                }
                // SAFETY: the driver's function of that name, which has the
                // signature OpenGL gives it: the field's.
                unsafe { std::mem::transmute::<*const c_void, _>(found) }
            }};
        }
        Some(Self {
            gen_textures: function!(c"glGenTextures"),
            delete_textures: function!(c"glDeleteTextures"),
            bind_texture: function!(c"glBindTexture"),
            bind_buffer: function!(c"glBindBuffer"),
            tex_parameter: function!(c"glTexParameteri"),
            pixel_store: function!(c"glPixelStorei"),
            get_integer: function!(c"glGetIntegerv"),
            tex_image: function!(c"glTexImage2D"),
            tex_sub_image: function!(c"glTexSubImage2D"),
        })
    }
}

#[derive(Default)]
struct Texture {
    id: u32,
    /// What it was made for.
    size: (u32, u32),
    /// To be put into it before the window is drawn.
    waiting: Option<VideoFrame>,
}

struct Textures {
    gl: Gl,
    videos: [[Texture; KEPT]; VIDEOS],
    next: [usize; VIDEOS],
}

thread_local! {
    /// The main window's, while it is drawn with OpenGL. Only the UI thread
    /// shows frames and draws.
    static TEXTURES: RefCell<Option<Textures>> = const { RefCell::new(None) };
}

/// The picture to show for `frame`.
pub fn picture(video: Video, frame: VideoFrame) -> Image {
    TEXTURES.with(|textures| match textures.borrow_mut().as_mut() {
        Some(textures) if fits(&frame) => textures.take(video, frame),
        _ => plain(&frame),
    })
}

/// A picture of its own, which can be kept.
pub fn plain(frame: &VideoFrame) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &frame.rgba,
        frame.width,
        frame.height,
    ))
}

/// Whether the frame is all there: the card reads as much as its size says.
fn fits(frame: &VideoFrame) -> bool {
    let bytes = u64::from(frame.width) * u64::from(frame.height) * 4;
    frame.width > 0 && frame.height > 0 && frame.rgba.len() as u64 == bytes
}

/// The window's drawing begins: textures can be made from now on.
pub fn set_up(api: &GraphicsAPI) {
    let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
        return;
    };
    let Some(gl) = Gl::load(get_proc_address) else {
        tracing::debug!("Video frames are ordinary pictures: an OpenGL function is missing");
        return;
    };
    let mut videos: [[Texture; KEPT]; VIDEOS] = Default::default();
    for texture in videos.iter_mut().flatten() {
        // SAFETY: the window's OpenGL context is current; one name is written.
        unsafe { (gl.gen_textures)(1, &mut texture.id) };
        if texture.id == 0 {
            return;
        }
    }
    TEXTURES.set(Some(Textures {
        gl,
        videos,
        next: [0; VIDEOS],
    }));
}

/// The window is about to be drawn: the frames it shows go to the card.
pub fn fill() {
    TEXTURES.with(|textures| {
        if let Some(textures) = textures.borrow_mut().as_mut() {
            textures.fill();
        }
    });
}

/// The window's drawing ends, and its textures with it.
pub fn tear_down() {
    if let Some(textures) = TEXTURES.take() {
        for texture in textures.videos.iter().flatten() {
            // SAFETY: the context they were made in is current.
            unsafe { (textures.gl.delete_textures)(1, &texture.id) };
        }
    }
}

impl Textures {
    fn take(&mut self, video: Video, frame: VideoFrame) -> Image {
        let video = video as usize;
        // A frame that was never drawn gives its place to this one.
        let last = (self.next[video] + KEPT - 1) % KEPT;
        let at = match self.videos[video][last].waiting {
            Some(_) => last,
            None => self.next[video],
        };
        self.next[video] = (at + 1) % KEPT;
        let texture = &mut self.videos[video][at];
        let Some(id) = NonZeroU32::new(texture.id) else {
            return plain(&frame);
        };
        let size = [frame.width, frame.height].into();
        texture.waiting = Some(frame);
        // SAFETY: made in the window's context; filled before it is drawn.
        unsafe { BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, size) }.build()
    }

    fn fill(&mut self) {
        let gl = &self.gl;
        let mut waiting = self
            .videos
            .iter_mut()
            .flatten()
            .filter(|texture| texture.waiting.is_some())
            .peekable();
        if waiting.peek().is_none() {
            return;
        }
        // SAFETY: the window's context is current while it is drawn. `fits`
        // checked that each frame holds the bytes its size asks for, and
        // what was set before is set again.
        unsafe {
            const STORED: [(u32, i32); 4] = [
                (UNPACK_ALIGNMENT, 4),
                (UNPACK_ROW_LENGTH, 0),
                (UNPACK_SKIP_ROWS, 0),
                (UNPACK_SKIP_PIXELS, 0),
            ];
            let read = |name| {
                let mut value = 0;
                (gl.get_integer)(name, &mut value);
                value
            };
            let bound = read(TEXTURE_BINDING_2D);
            let buffer = read(PIXEL_UNPACK_BUFFER_BINDING);
            let stored = STORED.map(|(name, _)| read(name));
            (gl.bind_buffer)(PIXEL_UNPACK_BUFFER, 0);
            for (name, value) in STORED {
                (gl.pixel_store)(name, value);
            }
            for texture in waiting {
                let Some(frame) = texture.waiting.take() else {
                    continue;
                };
                let (width, height) = (frame.width as i32, frame.height as i32);
                let pixels = frame.rgba.as_ptr().cast();
                (gl.bind_texture)(TEXTURE_2D, texture.id);
                if texture.size == (frame.width, frame.height) {
                    (gl.tex_sub_image)(
                        TEXTURE_2D,
                        0,
                        0,
                        0,
                        width,
                        height,
                        RGBA,
                        UNSIGNED_BYTE,
                        pixels,
                    );
                    continue;
                }
                for (name, value) in [
                    (TEXTURE_MIN_FILTER, LINEAR),
                    (TEXTURE_MAG_FILTER, LINEAR),
                    (TEXTURE_WRAP_S, CLAMP_TO_EDGE),
                    (TEXTURE_WRAP_T, CLAMP_TO_EDGE),
                ] {
                    (gl.tex_parameter)(TEXTURE_2D, name, value);
                }
                (gl.tex_image)(
                    TEXTURE_2D,
                    0,
                    RGBA8,
                    width,
                    height,
                    0,
                    RGBA,
                    UNSIGNED_BYTE,
                    pixels,
                );
                texture.size = (frame.width, frame.height);
            }
            for ((name, _), value) in STORED.into_iter().zip(stored) {
                (gl.pixel_store)(name, value);
            }
            (gl.bind_buffer)(PIXEL_UNPACK_BUFFER, buffer as u32);
            (gl.bind_texture)(TEXTURE_2D, bound as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, bytes: usize) -> VideoFrame {
        VideoFrame {
            width,
            height,
            rgba: vec![7; bytes],
        }
    }

    #[test]
    fn only_a_whole_frame_goes_to_the_card() {
        assert!(fits(&frame(4, 2, 32)));
        assert!(!fits(&frame(4, 2, 31)));
        assert!(!fits(&frame(0, 2, 0)));
    }

    #[test]
    fn without_opengl_a_frame_is_an_ordinary_picture() {
        fill();
        let picture = picture(Video::Source, frame(4, 2, 32));
        assert_eq!(picture.size(), [4, 2].into());
        assert!(picture.to_rgba8().is_some());
        tear_down();
    }
}
