//! A video's frames on the graphics card. Slint makes a new texture for every
//! new picture, which for a video is a third of the work of drawing the
//! window. Here a few textures are kept and filled again instead.
//!
//! A frame waits in the next texture's place until the window is drawn: only
//! then may OpenGL be used. Where the window isn't drawn with OpenGL, frames
//! stay ordinary pictures.
//!
//! Each texture has a buffer its frames go through, where the driver can do
//! that. Handed over directly, a frame of 0.5 to 1 MB, as the preview's is,
//! had Linux's drivers for Intel and AMD make a new buffer every time: 2.4 ms
//! instead of 0.3 (measured 2026-12-22).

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
    /// The whole picture of the clip that plays in Edit.
    EditWhole,
    Director,
}

const VIDEOS: usize = 4;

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
const MAJOR_VERSION: u32 = 0x821B;
const STREAM_DRAW: u32 = 0x88E0;
const MAP_WRITE: u32 = 0x2;
const MAP_INVALIDATE_RANGE: u32 = 0x4;
const MAP_UNSYNCHRONIZED: u32 = 0x20;
const SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
const ALREADY_SIGNALED: u32 = 0x911A;
const CONDITION_SATISFIED: u32 = 0x911C;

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
    buffers: Option<Buffers>,
}

/// And those for frames that go through buffers.
struct Buffers {
    gen_buffers: unsafe extern "system" fn(i32, *mut u32),
    delete_buffers: unsafe extern "system" fn(i32, *const u32),
    buffer_data: unsafe extern "system" fn(u32, isize, *const c_void, u32),
    map_buffer_range: unsafe extern "system" fn(u32, isize, isize, u32) -> *mut c_void,
    unmap_buffer: unsafe extern "system" fn(u32) -> u8,
    fence_sync: unsafe extern "system" fn(u32, u32) -> *const c_void,
    client_wait_sync: unsafe extern "system" fn(*const c_void, u32, u64) -> u32,
    delete_sync: unsafe extern "system" fn(*const c_void),
}

/// The driver's function of that name; ends the function it is used in with
/// `None` if there is none.
macro_rules! function {
    ($find:ident, $name:literal) => {{
        let found = $find($name);
        if found.is_null() {
            return None;
        }
        // SAFETY: the driver's function of that name, which has the
        // signature OpenGL gives it: the field's.
        unsafe { std::mem::transmute::<*const c_void, _>(found) }
    }};
}

impl Buffers {
    /// `None` if the driver lacks one of them.
    #[allow(clippy::missing_transmute_annotations)]
    fn load(find: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        Some(Self {
            gen_buffers: function!(find, c"glGenBuffers"),
            delete_buffers: function!(find, c"glDeleteBuffers"),
            buffer_data: function!(find, c"glBufferData"),
            map_buffer_range: function!(find, c"glMapBufferRange"),
            unmap_buffer: function!(find, c"glUnmapBuffer"),
            fence_sync: function!(find, c"glFenceSync"),
            client_wait_sync: function!(find, c"glClientWaitSync"),
            delete_sync: function!(find, c"glDeleteSync"),
        })
    }
}

impl Gl {
    /// `None` if the driver lacks one of them.
    // Each is turned into its field's type.
    #[allow(clippy::missing_transmute_annotations)]
    fn load(find: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        let get_integer: unsafe extern "system" fn(u32, *mut i32) =
            function!(find, c"glGetIntegerv");
        // Before version 3 there is no such number, and it stays 0.
        let mut version = 0;
        // SAFETY: the window's OpenGL context is current; one number is
        // written.
        unsafe { get_integer(MAJOR_VERSION, &mut version) };
        Some(Self {
            gen_textures: function!(find, c"glGenTextures"),
            delete_textures: function!(find, c"glDeleteTextures"),
            bind_texture: function!(find, c"glBindTexture"),
            bind_buffer: function!(find, c"glBindBuffer"),
            tex_parameter: function!(find, c"glTexParameteri"),
            pixel_store: function!(find, c"glPixelStorei"),
            get_integer,
            tex_image: function!(find, c"glTexImage2D"),
            tex_sub_image: function!(find, c"glTexSubImage2D"),
            // The driver may know their names all the same.
            buffers: (version >= 3).then(|| Buffers::load(find)).flatten(),
        })
    }

    /// Puts a frame's bytes into the texture's buffer and leaves that bound:
    /// the texture is filled from it. `false` where the bytes themselves are
    /// to be used, as while the card still reads the frame before.
    ///
    /// # Safety
    ///
    /// The context the texture was made in must be current.
    unsafe fn put_into_buffer(&self, texture: &mut Texture, rgba: &[u8]) -> bool {
        let Some(buffers) = self.buffers.as_ref().filter(|_| texture.buffer != 0) else {
            return false;
        };
        if !texture.being_read.is_null() {
            let read = (buffers.client_wait_sync)(texture.being_read, 0, 0);
            if !matches!(read, ALREADY_SIGNALED | CONDITION_SATISFIED) {
                return false;
            }
            (buffers.delete_sync)(texture.being_read);
            texture.being_read = std::ptr::null();
        }
        let length = rgba.len() as isize;
        (self.bind_buffer)(PIXEL_UNPACK_BUFFER, texture.buffer);
        if texture.room != rgba.len() {
            (buffers.buffer_data)(PIXEL_UNPACK_BUFFER, length, std::ptr::null(), STREAM_DRAW);
            texture.room = rgba.len();
        }
        // Nothing reads it now, so there is nothing to wait for.
        let access = MAP_WRITE | MAP_INVALIDATE_RANGE | MAP_UNSYNCHRONIZED;
        let room = (buffers.map_buffer_range)(PIXEL_UNPACK_BUFFER, 0, length, access);
        let filled = !room.is_null() && {
            std::ptr::copy_nonoverlapping(rgba.as_ptr(), room.cast(), rgba.len());
            (buffers.unmap_buffer)(PIXEL_UNPACK_BUFFER) != 0
        };
        if !filled {
            (self.bind_buffer)(PIXEL_UNPACK_BUFFER, 0);
        }
        filled
    }

    /// The texture was told to be filled from its buffer, which is bound.
    ///
    /// # Safety
    ///
    /// The context the texture was made in must be current.
    unsafe fn buffer_is_being_read(&self, texture: &mut Texture) {
        if let Some(buffers) = &self.buffers {
            texture.being_read = (buffers.fence_sync)(SYNC_GPU_COMMANDS_COMPLETE, 0);
            if texture.being_read.is_null() {
                // When it is read can't be told: the next frame gets a new one.
                texture.room = 0;
            }
        }
        (self.bind_buffer)(PIXEL_UNPACK_BUFFER, 0);
    }
}

struct Texture {
    id: u32,
    /// What it was made for.
    size: (u32, u32),
    /// To be put into it before the window is drawn.
    waiting: Option<VideoFrame>,
    /// What its frames go through, or 0, and how many bytes that has room for.
    buffer: u32,
    room: usize,
    /// Tells when the card has read the buffer; null if it isn't reading it.
    being_read: *const c_void,
}

impl Default for Texture {
    fn default() -> Self {
        Self {
            id: 0,
            size: (0, 0),
            waiting: None,
            buffer: 0,
            room: 0,
            being_read: std::ptr::null(),
        }
    }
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
        // SAFETY: the window's OpenGL context is current; one name is written
        // each.
        unsafe {
            (gl.gen_textures)(1, &mut texture.id);
            if let Some(buffers) = &gl.buffers {
                (buffers.gen_buffers)(1, &mut texture.buffer);
            }
        }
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
            // SAFETY: the context they were made in is current. Deleting
            // the buffer 0 or no fence does nothing.
            unsafe {
                (textures.gl.delete_textures)(1, &texture.id);
                if let Some(buffers) = &textures.gl.buffers {
                    (buffers.delete_buffers)(1, &texture.buffer);
                    (buffers.delete_sync)(texture.being_read);
                }
            }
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
                (gl.bind_texture)(TEXTURE_2D, texture.id);
                if texture.size == (frame.width, frame.height) {
                    let from_buffer = gl.put_into_buffer(texture, &frame.rgba);
                    let pixels = match from_buffer {
                        // From the start of the buffer.
                        true => std::ptr::null(),
                        false => frame.rgba.as_ptr().cast(),
                    };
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
                    if from_buffer {
                        gl.buffer_is_being_read(texture);
                    }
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
                    frame.rgba.as_ptr().cast(),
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

    /// An OpenGL context without a window, current on this thread, and the
    /// library its functions are found with. `None` where there is none, as
    /// on a build server without a driver.
    #[cfg(target_os = "linux")]
    fn context() -> Option<&'static libloading::Library> {
        type Create = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *const i32) -> usize;
        const SURFACELESS: u32 = 0x31DD;
        const OPENGL_ES: u32 = 0x30A0;
        const NONE: i32 = 0x3038;
        // Of version 2 at least, as Slint asks for it.
        const VERSION: [i32; 3] = [0x3098, 2, NONE];
        const COLOURS: [i32; 5] = [0x3040, 4, 0x3033, 0, NONE];
        // SAFETY: EGL's functions with the signatures it gives them; what
        // they write goes into variables of its size.
        unsafe {
            let egl = libloading::Library::new("libEGL.so.1").ok()?;
            let display = *egl
                .get::<unsafe extern "C" fn(u32, usize, usize) -> *mut c_void>(
                    b"eglGetPlatformDisplay\0",
                )
                .ok()?;
            let initialize = *egl
                .get::<unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32>(
                    b"eglInitialize\0",
                )
                .ok()?;
            let bind_api = *egl
                .get::<unsafe extern "C" fn(u32) -> u32>(b"eglBindAPI\0")
                .ok()?;
            let choose = *egl
                .get::<unsafe extern "C" fn(
                    *mut c_void,
                    *const i32,
                    *mut *mut c_void,
                    i32,
                    *mut i32,
                ) -> u32>(b"eglChooseConfig\0")
                .ok()?;
            let create = *egl.get::<Create>(b"eglCreateContext\0").ok()?;
            let make_current = *egl
                .get::<unsafe extern "C" fn(*mut c_void, usize, usize, usize) -> u32>(
                    b"eglMakeCurrent\0",
                )
                .ok()?;
            let display = display(SURFACELESS, 0, 0);
            let (mut major, mut minor, mut found) = (0, 0, 0);
            if display.is_null() || initialize(display, &mut major, &mut minor) == 0 {
                return None;
            }
            let mut config = std::ptr::null_mut();
            bind_api(OPENGL_ES);
            choose(display, COLOURS.as_ptr(), &mut config, 1, &mut found);
            let context = create(display, config, 0, VERSION.as_ptr());
            // Never unloaded: the thread's context lives as long as it does.
            (context != 0 && make_current(display, 0, 0, context) != 0)
                .then(|| &*Box::leak(Box::new(egl)))
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn frames_are_on_the_card_as_they_came() {
        const FRAMEBUFFER: u32 = 0x8D40;
        const COLOR_ATTACHMENT: u32 = 0x8CE0;
        let Some(egl) = context() else {
            eprintln!("Skipping: OpenGL without a window is needed");
            return;
        };
        let find = |name: &CStr| {
            // SAFETY: the function has this signature.
            unsafe {
                let find = egl
                    .get::<unsafe extern "C" fn(*const std::ffi::c_char) -> *const c_void>(
                        b"eglGetProcAddress\0",
                    )
                    .unwrap();
                find(name.as_ptr())
            }
        };
        // SAFETY: OpenGL's functions with the signatures it gives them.
        let (gen_framebuffers, bind_framebuffer, attach, read_pixels, error) = unsafe {
            (
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(i32, *mut u32)>(find(
                    c"glGenFramebuffers",
                )),
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32, u32)>(find(
                    c"glBindFramebuffer",
                )),
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32, u32, u32, u32, i32)>(
                    find(c"glFramebufferTexture2D"),
                ),
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void),
                >(find(c"glReadPixels")),
                std::mem::transmute::<*const c_void, unsafe extern "C" fn() -> u32>(find(
                    c"glGetError",
                )),
            )
        };
        set_up(&GraphicsAPI::NativeOpenGL {
            get_proc_address: &find,
        });
        let mut reader = 0;
        // SAFETY: the context is current.
        unsafe { gen_framebuffers(1, &mut reader) };
        // As many as fill each texture several times, then of other sizes,
        // and two at once.
        let sizes = [(640, 360); 14].into_iter().chain([
            (3, 5),
            (202, 360),
            (202, 360),
            (640, 360),
            (640, 360),
        ]);
        let mut through_buffers = 0;
        for (number, (width, height)) in sizes.enumerate() {
            let sent = |video: Video| VideoFrame {
                width,
                height,
                rgba: (0..width * height * 4)
                    .map(|i| (i / 3 + i / 1021 + number as u32 * 37 + video as u32) as u8)
                    .collect(),
            };
            for video in [Video::Source, Video::Edit] {
                let image = picture(video, sent(video));
                assert_eq!(image.size(), [width, height].into());
                assert!(image.to_rgba8().is_none(), "it is on the card");
            }
            fill();
            for video in [Video::Source, Video::Edit] {
                let (id, read) = TEXTURES.with_borrow(|textures| {
                    let textures = textures.as_ref().unwrap();
                    let at = (textures.next[video as usize] + KEPT - 1) % KEPT;
                    let texture = &textures.videos[video as usize][at];
                    assert!(texture.waiting.is_none());
                    assert_eq!(texture.size, (width, height));
                    (texture.id, texture.being_read)
                });
                through_buffers += usize::from(!read.is_null());
                let mut there = vec![0u8; (width * height * 4) as usize];
                // SAFETY: the context is current, and `there` holds the
                // picture.
                unsafe {
                    bind_framebuffer(FRAMEBUFFER, reader);
                    attach(FRAMEBUFFER, COLOR_ATTACHMENT, TEXTURE_2D, id, 0);
                    let (w, h) = (width as i32, height as i32);
                    read_pixels(0, 0, w, h, RGBA, UNSIGNED_BYTE, there.as_mut_ptr().cast());
                    bind_framebuffer(FRAMEBUFFER, 0);
                }
                assert!(there == sent(video).rgba, "frame {number} of {video:?}");
            }
        }
        // SAFETY: the context is current.
        assert_eq!(unsafe { error() }, 0);
        let buffers = TEXTURES.with_borrow(|t| t.as_ref().unwrap().gl.buffers.is_some());
        assert_eq!(through_buffers > 20, buffers, "{through_buffers}");
        tear_down();
        // SAFETY: the context is current.
        assert_eq!(unsafe { error() }, 0);
        let after = picture(Video::Source, frame(4, 2, 32));
        assert!(after.to_rgba8().is_some());
    }
}
