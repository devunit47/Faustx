#[path = "../../../assets/icons/ico.rs"]
mod ico;

const ICO_BYTES: &[u8; include_bytes!("../../../assets/icons/faustx.ico").len()] =
    include_bytes!("../../../assets/icons/faustx.ico");

// CreateIconFromResourceEx requires DWORD-aligned image data. The ICO entry
// offsets are also padded to a multiple of four.
#[repr(align(4))]
struct AlignedIcon([u8; ICO_BYTES.len()]);

static ICON: AlignedIcon = AlignedIcon(*ICO_BYTES);

fn images() -> impl Iterator<Item = (u16, &'static [u8])> {
    ico::images(&ICON.0).map(|(entry, bytes)| {
        let size = if entry[0] == 0 {
            256
        } else {
            u16::from(entry[0])
        };
        (size, bytes)
    })
}

pub(super) fn image(size: u16) -> Option<&'static [u8]> {
    images()
        .find(|&(width, _)| width == size)
        .map(|(_, bytes)| bytes)
}

pub(super) fn tray_rgba(preferred_size: i32) -> Option<(u32, Vec<u8>)> {
    let (size, dib) = images()
        .filter(|&(width, _)| width <= 64)
        .min_by_key(|&(width, _)| i32::from(width).abs_diff(preferred_size))?;
    Some((u32::from(size), dib_rgba(size, dib)?))
}

fn dib_rgba(size: u16, dib: &[u8]) -> Option<Vec<u8>> {
    // ICO entries through 64 px are bottom-up BGRA DIBs with a BITMAPINFOHEADER.
    let stride = usize::from(size) * 4;
    let pixels = dib.get(40..40 + stride * usize::from(size))?;
    let mut rgba = Vec::with_capacity(pixels.len());
    for row in pixels.chunks_exact(stride).rev() {
        for bgra in row.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
        }
    }
    Some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ico_contains_all_requested_sizes() {
        let sizes: Vec<_> = images().map(|(size, _)| size).collect();
        assert_eq!(sizes, [16, 20, 24, 32, 48, 64, 256]);
        for (size, image) in images() {
            assert!(image.as_ptr().addr().is_multiple_of(4));
            if size == 256 {
                assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(&image[16..24], &[0, 0, 1, 0, 0, 0, 1, 0]);
            } else {
                assert_eq!(&image[4..8], &i32::from(size).to_le_bytes());
                assert_eq!(&image[8..12], &(i32::from(size) * 2).to_le_bytes());
            }
        }
    }

    #[test]
    fn tray_images_have_transparency_white_and_cyan() -> Result<(), &'static str> {
        for size in [16, 20, 24, 32, 48, 64] {
            let (width, rgba) = tray_rgba(size).ok_or("missing tray icon")?;
            assert_eq!(i32::try_from(width), Ok(size));
            assert_eq!(u32::try_from(rgba.len()), Ok(width * width * 4));
            assert!(rgba[3] < 255);
            assert!(rgba.as_chunks::<4>().0.contains(&[255; 4]));
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| px[3] == 255 && px[2] > px[0])
            );
        }
        Ok(())
    }
}
