use std::io::{self, Write};

use arboard::{Clipboard, ImageData};
use image::{
    ImageEncoder, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

use crate::{Error, Result, Trace, editor::Region, platform::MAX_BYTES};

pub struct Confirmed {
    pub frame: RgbaImage,
    pub region: Region,
}

#[derive(Default)]
struct Png(Vec<u8>);

impl Write for Png {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_BYTES - self.0.len() {
            return Err(io::Error::other("PNG 超出大小限制"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Png::default();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub)
        .write_image(
            image,
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|_| Error::Output)?;
    Ok(bytes.0)
}

pub fn save(
    path: &std::path::Path,
    write: impl FnOnce(&mut tempfile::NamedTempFile) -> Result<()>,
) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| Error::Output)?;
    write(&mut temp)?;
    temp.as_file().sync_all().map_err(|_| Error::Output)?;
    temp.persist_noclobber(path).map_err(|_| Error::Output)?;
    Ok(())
}

fn shared_clipboard(clipboard: &mut Option<Clipboard>) -> Result<&mut Clipboard> {
    // X11 等环境由原进程持续持有已确认的选区，不能随 CLI 退出而释放。
    if clipboard.is_none() {
        *clipboard = Some(Clipboard::new().map_err(|_| Error::Output)?);
    }
    clipboard.as_mut().ok_or(Error::Output)
}

pub fn copy_color(value: String, clipboard: &mut Option<Clipboard>) -> Result<()> {
    shared_clipboard(clipboard)?
        .set_text(value)
        .map_err(|_| Error::Output)
}

pub fn copy(result: Confirmed, clipboard: &mut Option<Clipboard>, trace: &Trace) -> Result<()> {
    let image = result.region.crop(result.frame);
    trace.mark("crop_done");
    shared_clipboard(clipboard)?
        .set_image(ImageData {
            width: image.width() as usize,
            height: image.height() as usize,
            bytes: image.into_raw().into(),
        })
        .map_err(|_| Error::Output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn png_contains_only_selected_original_pixels() {
        let source = RgbaImage::from_fn(8, 6, |x, y| Rgba([x as u8, y as u8, 250, 255]));
        let cropped = Region {
            x: 2,
            y: 1,
            width: 5,
            height: 4,
        }
        .crop(source);
        let bytes = png(&cropped).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (5, 4));
        for (x, y) in [(0, 0), (4, 0), (4, 3), (0, 3)] {
            assert_eq!(
                decoded.get_pixel(x, y).0,
                [x as u8 + 2, y as u8 + 1, 250, 255]
            );
        }
    }
}
