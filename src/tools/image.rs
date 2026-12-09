//! Image detection, format normalization and bounded resizing for `read`.
//!
//! Modelled after Pi's `mime.ts`, `image-process.ts` and `image-resize-core.ts`:
//! - Magic-byte sniffing for PNG (non-animated), JPEG (non-JPEG-LS), GIF, WebP and BMP.
//! - BMP is converted to PNG so inline multimodal providers accept it.
//! - Large images are downscaled to fit within max dimensions and base64 payload
//!   limits, picking the smaller of PNG vs JPEG and progressively reducing quality
//!   and dimensions if needed.

use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use std::io::Cursor;

pub const IMAGE_SNIFF_BYTES: usize = 4100;
/// Maximum raw file size accepted for image decoding (20 MiB) to protect VPS memory.
pub const MAX_RAW_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Hard pre-decode dimension and pixel caps to prevent decompression bombs from
/// OOM-killing a resource-constrained VPS (32 MP ≈ 128 MiB RGBA).
pub const MAX_DECODE_DIMENSION: u32 = 16_384;
pub const MAX_DECODE_PIXELS: u64 = 32_000_000;
pub const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_IMAGE_WIDTH: u32 = 2000;
pub const MAX_IMAGE_HEIGHT: u32 = 2000;
/// Maximum base64 payload sent inline (~2 MiB base64 ≈ 1.5 MiB binary).
pub const MAX_IMAGE_BASE64_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_JPEG_QUALITY: u8 = 80;
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

#[derive(Clone, Debug)]
pub struct ProcessedImage {
    pub data: String,
    pub mime_type: String,
    pub original_width: u32,
    pub original_height: u32,
    pub width: u32,
    pub height: u32,
    pub was_resized: bool,
    pub hints: Vec<String>,
}

/// Sniffs supported image magic bytes from the start of a file buffer.
pub fn detect_supported_mime_type(buffer: &[u8]) -> Option<&'static str> {
    if buffer.len() >= 4 && buffer[0] == 0xff && buffer[1] == 0xd8 && buffer[2] == 0xff {
        // Exclude JPEG-LS (SOF55 = 0xF7).
        return (buffer[3] != 0xf7).then_some("image/jpeg");
    }
    if buffer.starts_with(&PNG_SIGNATURE) {
        return (is_png(buffer) && !is_animated_png(buffer)).then_some("image/png");
    }
    if buffer.starts_with(b"GIF87a") || buffer.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if buffer.len() >= 12 && &buffer[0..4] == b"RIFF" && &buffer[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if buffer.starts_with(b"BM") && is_bmp(buffer) {
        return Some("image/bmp");
    }
    None
}

fn is_png(buffer: &[u8]) -> bool {
    buffer.len() >= 16
        && u32::from_be_bytes([buffer[8], buffer[9], buffer[10], buffer[11]]) == 13
        && &buffer[12..16] == b"IHDR"
}

fn is_animated_png(buffer: &[u8]) -> bool {
    let mut offset = PNG_SIGNATURE.len();
    while offset + 8 <= buffer.len() {
        let len = u32::from_be_bytes([
            buffer[offset],
            buffer[offset + 1],
            buffer[offset + 2],
            buffer[offset + 3],
        ]) as usize;
        let kind = &buffer[offset + 4..offset + 8];
        if kind == b"acTL" {
            return true;
        }
        if kind == b"IDAT" {
            return false;
        }
        let Some(next) = offset.checked_add(12).and_then(|n| n.checked_add(len)) else {
            return false;
        };
        if next <= offset || next > buffer.len() {
            return false;
        }
        offset = next;
    }
    false
}

fn is_bmp(buffer: &[u8]) -> bool {
    if buffer.len() < 26 {
        return false;
    }
    let declared_size = u32::from_le_bytes([buffer[2], buffer[3], buffer[4], buffer[5]]);
    let pixel_offset = u32::from_le_bytes([buffer[10], buffer[11], buffer[12], buffer[13]]);
    let dib_size = u32::from_le_bytes([buffer[14], buffer[15], buffer[16], buffer[17]]);
    if declared_size != 0 && declared_size < 26 {
        return false;
    }
    if pixel_offset < 14u32.saturating_add(dib_size) {
        return false;
    }
    if declared_size != 0 && pixel_offset >= declared_size {
        return false;
    }
    let (planes, bpp) = if dib_size == 12 {
        (
            u16::from_le_bytes([buffer[22], buffer[23]]),
            u16::from_le_bytes([buffer[24], buffer[25]]),
        )
    } else if (40..=124).contains(&dib_size) {
        if buffer.len() < 30 {
            return false;
        }
        (
            u16::from_le_bytes([buffer[26], buffer[27]]),
            u16::from_le_bytes([buffer[28], buffer[29]]),
        )
    } else {
        return false;
    };
    planes == 1 && matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32)
}

fn format_for_mime(mime_type: &str) -> Option<ImageFormat> {
    match mime_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        "image/bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

fn encode_png(img: &image::DynamicImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

fn encode_jpeg(img: &image::DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let rgb = img.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(&rgb)?;
    Ok(out)
}

fn base64_len(raw_len: usize) -> usize {
    raw_len.div_ceil(3) * 4
}

/// Decodes, normalizes (converting BMP to PNG), and downscales an image if it
/// exceeds the inline dimension or base64 payload bounds.
pub fn process_image(bytes: &[u8], mime_type: &str) -> Result<ProcessedImage> {
    process_image_with_limits(
        bytes,
        mime_type,
        MAX_IMAGE_WIDTH,
        MAX_IMAGE_HEIGHT,
        MAX_IMAGE_BASE64_BYTES,
    )
}

pub fn process_image_with_limits(
    bytes: &[u8],
    mime_type: &str,
    max_width: u32,
    max_height: u32,
    max_base64_bytes: usize,
) -> Result<ProcessedImage> {
    let format = format_for_mime(mime_type)
        .ok_or_else(|| anyhow::anyhow!("unsupported image format `{mime_type}`"))?;

    // Inspect dimensions from the header before allocating pixel buffers so
    // tiny compressed decompression bombs (e.g. 50000x50000 PNG) are rejected
    // without allocating hundreds of megabytes of RAM.
    let (header_width, header_height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|error| anyhow::anyhow!("failed to decode {mime_type} image header: {error}"))?;
    if header_width == 0 || header_height == 0 {
        bail!("image has zero dimensions");
    }
    let pixels = u64::from(header_width).saturating_mul(u64::from(header_height));
    if header_width > MAX_DECODE_DIMENSION
        || header_height > MAX_DECODE_DIMENSION
        || pixels > MAX_DECODE_PIXELS
    {
        bail!(
            "image dimensions {header_width}x{header_height} ({:.1} MP) exceed the safe decoding limit ({MAX_DECODE_DIMENSION}px max edge, {} MP max pixels); resize it first with `bash`",
            pixels as f64 / 1_000_000.0,
            MAX_DECODE_PIXELS / 1_000_000
        );
    }

    let mut decode_limits = Limits::default();
    decode_limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    decode_limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    decode_limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(decode_limits);
    let decoded = reader
        .decode()
        .map_err(|error| anyhow::anyhow!("failed to decode {mime_type} image: {error}"))?;
    let original_width = decoded.width();
    let original_height = decoded.height();
    if original_width == 0 || original_height == 0 {
        bail!("image has zero dimensions");
    }

    let converted_from = (mime_type == "image/bmp").then_some("image/bmp");
    let (working_bytes, working_mime) = if mime_type == "image/bmp" {
        (encode_png(&decoded)?, "image/png")
    } else {
        (bytes.to_vec(), mime_type)
    };

    if original_width <= max_width
        && original_height <= max_height
        && base64_len(working_bytes.len()) <= max_base64_bytes
    {
        let mut hints = Vec::new();
        if let Some(from) = converted_from {
            hints.push(format!("[Image converted from {from} to {working_mime}.]"));
        }
        return Ok(ProcessedImage {
            data: STANDARD.encode(&working_bytes),
            mime_type: working_mime.to_owned(),
            original_width,
            original_height,
            width: original_width,
            height: original_height,
            was_resized: false,
            hints,
        });
    }

    let mut current_width = original_width;
    let mut current_height = original_height;
    if current_width > max_width {
        current_height =
            ((current_height as u64 * max_width as u64) / current_width as u64).max(1) as u32;
        current_width = max_width;
    }
    if current_height > max_height {
        current_width =
            ((current_width as u64 * max_height as u64) / current_height as u64).max(1) as u32;
        current_height = max_height;
    }

    let qualities = [DEFAULT_JPEG_QUALITY, 70, 55, 40];
    loop {
        let resized = decoded.resize_exact(current_width, current_height, FilterType::Lanczos3);
        let png = encode_png(&resized)?;
        let jpeg_default = encode_jpeg(&resized, qualities[0])?;

        // Prefer the smaller of PNG and default-quality JPEG first.
        let primary: [(&str, Vec<u8>); 2] = if jpeg_default.len() < png.len() {
            [("image/jpeg", jpeg_default), ("image/png", png)]
        } else {
            [("image/png", png), ("image/jpeg", jpeg_default)]
        };

        let mut chosen: Option<(&str, Vec<u8>)> = None;
        for (mime, candidate) in primary {
            if base64_len(candidate.len()) <= max_base64_bytes {
                chosen = Some((mime, candidate));
                break;
            }
        }
        if chosen.is_none() {
            for &quality in &qualities[1..] {
                let candidate = encode_jpeg(&resized, quality)?;
                if base64_len(candidate.len()) <= max_base64_bytes {
                    chosen = Some(("image/jpeg", candidate));
                    break;
                }
            }
        }

        if let Some((final_mime, final_bytes)) = chosen {
            let mut hints = Vec::new();
            if let Some(from) = converted_from
                && from != final_mime
            {
                hints.push(format!("[Image converted from {from} to {final_mime}.]"));
            }
            let scale = original_width as f64 / current_width as f64;
            hints.push(format!(
                "[Image: original {original_width}x{original_height}, displayed at {current_width}x{current_height}. Multiply coordinates by {scale:.2} to map to original image.]"
            ));
            return Ok(ProcessedImage {
                data: STANDARD.encode(&final_bytes),
                mime_type: final_mime.to_owned(),
                original_width,
                original_height,
                width: current_width,
                height: current_height,
                was_resized: true,
                hints,
            });
        }

        if current_width == 1 && current_height == 1 {
            bail!("could not resize image below the inline size limit");
        }
        let next_width = if current_width == 1 {
            1
        } else {
            ((current_width as f64 * 0.75).floor() as u32).max(1)
        };
        let next_height = if current_height == 1 {
            1
        } else {
            ((current_height as f64 * 0.75).floor() as u32).max(1)
        };
        if next_width == current_width && next_height == current_height {
            bail!("could not resize image below the inline size limit");
        }
        current_width = next_width;
        current_height = next_height;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]);
        }
        encode_png(&DynamicImage::ImageRgba8(img)).unwrap()
    }

    #[test]
    fn sniffs_png_and_rejects_plain_text() {
        let png = make_png(4, 4);
        assert_eq!(detect_supported_mime_type(&png), Some("image/png"));
        assert_eq!(detect_supported_mime_type(b"hello world"), None);
    }

    #[test]
    fn small_png_is_kept_without_resizing() {
        let png = make_png(32, 24);
        let processed = process_image(&png, "image/png").unwrap();
        assert_eq!(processed.mime_type, "image/png");
        assert_eq!(processed.width, 32);
        assert_eq!(processed.height, 24);
        assert!(!processed.was_resized);
        assert!(processed.hints.is_empty());
    }

    #[test]
    fn oversized_image_is_resized_with_coordinate_hint() {
        let png = make_png(400, 200);
        let processed =
            process_image_with_limits(&png, "image/png", 100, 100, MAX_IMAGE_BASE64_BYTES).unwrap();
        assert!(processed.was_resized);
        assert_eq!(processed.width, 100);
        assert_eq!(processed.height, 50);
        assert!(
            processed
                .hints
                .iter()
                .any(|h| h.contains("original 400x200, displayed at 100x50"))
        );
    }

    #[test]
    fn bmp_is_converted_to_png() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::new(8, 8));
        let mut bmp = Cursor::new(Vec::new());
        img.write_to(&mut bmp, ImageFormat::Bmp).unwrap();
        let bmp = bmp.into_inner();
        assert_eq!(detect_supported_mime_type(&bmp), Some("image/bmp"));
        let processed = process_image(&bmp, "image/bmp").unwrap();
        assert_eq!(processed.mime_type, "image/png");
        assert!(
            processed
                .hints
                .iter()
                .any(|h| h.contains("converted from image/bmp to image/png"))
        );
    }
}
