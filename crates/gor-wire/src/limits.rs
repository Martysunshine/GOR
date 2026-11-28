//! Frame sizes a worker accepts. MuJoCo ends the whole process (`exit(1)`) when an offscreen
//! buffer is larger than the driver allows, so the worker checks the size *before* it touches
//! MuJoCo and answers an oversized request with an `Error`. The host can run the same check to
//! avoid sending a request that is certain to be refused.
//!
//! Sizes are in **pixels** (panel points x pixels_per_point).

use std::fmt;

/// Longest side, pixels.
pub const MAX_FRAME_SIDE: u32 = 16384;
/// Total pixel budget (8192 x 8192). A frame this large is 192 MiB of RGB and a multisampled
/// offscreen buffer several times that; anything above is refused.
pub const MAX_FRAME_PIXELS: u64 = 8192 * 8192;

/// Why a frame size was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSizeError {
    /// Width or height is zero.
    Empty { width: u32, height: u32 },
    /// A side is longer than [`MAX_FRAME_SIDE`].
    SideTooLong { width: u32, height: u32 },
    /// `width * height` is more than [`MAX_FRAME_PIXELS`].
    TooManyPixels { width: u32, height: u32 },
    /// A side is longer than the driver's `GL_MAX_RENDERBUFFER_SIZE`.
    ExceedsDriver {
        width: u32,
        height: u32,
        max_renderbuffer: u32,
    },
}

impl fmt::Display for FrameSizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty { width, height } => {
                write!(f, "frame size {width} x {height} has an empty side")
            }
            Self::SideTooLong { width, height } => {
                write!(
                    f,
                    "frame size {width} x {height} has a side longer than {MAX_FRAME_SIDE} pixels"
                )
            }
            Self::TooManyPixels { width, height } => write!(
                f,
                "frame size {width} x {height} is {} pixels; the limit is {MAX_FRAME_PIXELS}",
                u64::from(width) * u64::from(height)
            ),
            Self::ExceedsDriver {
                width,
                height,
                max_renderbuffer,
            } => write!(
                f,
                "frame size {width} x {height} is larger than this graphics driver's limit of {max_renderbuffer} pixels per side"
            ),
        }
    }
}

impl std::error::Error for FrameSizeError {}

/// Checks a frame size. `gl_max_renderbuffer` is the driver's `GL_MAX_RENDERBUFFER_SIZE` when known
/// (`None` or zero: not known, only the fixed limits apply).
pub fn validate_frame_size(
    width: u32,
    height: u32,
    gl_max_renderbuffer: Option<u32>,
) -> Result<(), FrameSizeError> {
    if width == 0 || height == 0 {
        return Err(FrameSizeError::Empty { width, height });
    }
    if width > MAX_FRAME_SIDE || height > MAX_FRAME_SIDE {
        return Err(FrameSizeError::SideTooLong { width, height });
    }
    if u64::from(width) * u64::from(height) > MAX_FRAME_PIXELS {
        return Err(FrameSizeError::TooManyPixels { width, height });
    }
    if let Some(max) = gl_max_renderbuffer.filter(|&m| m > 0)
        && (width > max || height > max)
    {
        return Err(FrameSizeError::ExceedsDriver {
            width,
            height,
            max_renderbuffer: max,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_sizes_pass() {
        for (w, h) in [
            (1, 1),
            (320, 200),
            (1280, 800),
            (3840, 2160),
            (8192, 8192),
            (16384, 4096),
        ] {
            assert_eq!(validate_frame_size(w, h, Some(16384)), Ok(()), "{w}x{h}");
        }
    }

    #[test]
    fn empty_oversized_and_driver_limited_sizes_are_refused() {
        assert!(matches!(
            validate_frame_size(0, 100, None),
            Err(FrameSizeError::Empty { .. })
        ));
        assert!(matches!(
            validate_frame_size(100, 0, None),
            Err(FrameSizeError::Empty { .. })
        ));
        assert!(matches!(
            validate_frame_size(16385, 10, None),
            Err(FrameSizeError::SideTooLong { .. })
        ));
        assert!(matches!(
            validate_frame_size(u32::MAX, u32::MAX, None),
            Err(FrameSizeError::SideTooLong { .. })
        ));
        assert!(matches!(
            validate_frame_size(8193, 8192, None),
            Err(FrameSizeError::TooManyPixels { .. })
        ));
        assert!(matches!(
            validate_frame_size(4096, 4097, Some(4096)),
            Err(FrameSizeError::ExceedsDriver { .. })
        ));
        // Unknown (None) or zero driver limit means only the fixed limits apply.
        assert_eq!(validate_frame_size(4096, 4096, Some(0)), Ok(()));
    }

    #[test]
    fn messages_name_the_size() {
        let e = validate_frame_size(20000, 10, None).unwrap_err();
        assert!(e.to_string().contains("20000 x 10"));
    }
}
