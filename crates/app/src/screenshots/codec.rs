//! 剪贴板截图的内存解码、缩略图生成与 PNG 编码。
//!
//! 只接受按真实内容识别出的 PNG、TIFF 与 JPEG。输入、解码、缩略图和编码输出共享
//! 固定的内存上限；错误以中文返回，不记录图片内容或元数据。

use image::{ColorType, DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};
use std::io::{self, Cursor, Write};

const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
const MEMORY_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
const THUMBNAIL_MAX_WIDTH: u32 = 360;
const THUMBNAIL_MAX_HEIGHT: u32 = 180;
const ENCODER_WORKING_BYTES: u64 = 4 * 1024 * 1024;

const INPUT_TOO_LARGE_MESSAGE: &str = "图片大小超过 64 MiB 上限，请缩小图片或重新截图";
const EMPTY_INPUT_MESSAGE: &str = "未检测到图片数据";
const UNKNOWN_FORMAT_MESSAGE: &str = "无法识别图片格式，仅支持 PNG、TIFF 或 JPEG";
const UNSUPPORTED_FORMAT_MESSAGE: &str = "不支持的图片格式，仅支持 PNG、TIFF 或 JPEG";
const INVALID_DIMENSIONS_MESSAGE: &str = "图片尺寸无效";
const PIXEL_LIMIT_MESSAGE: &str = "图片超过 4000 万像素上限，请缩小图片后重试";
const MEMORY_BUDGET_MESSAGE: &str = "图片处理预计超过 256 MiB 内存预算，请缩小图片后重试";
const MEMORY_ENCODE_MESSAGE: &str = "编码后的图片超过 256 MiB 内存预算，请缩小图片后重试";
const DECODE_LIMITS_MESSAGE: &str = "图片解码超出内存或尺寸限制，请缩小图片后重试";
const DECODE_FAILED_MESSAGE: &str = "图片内容已损坏或无法解码";
const DECODE_GENERIC_MESSAGE: &str = "图片解码失败";
const DECODE_SIZE_MISMATCH_MESSAGE: &str = "图片解码尺寸与声明不一致";
const ZERO_OUTPUT_LIMIT_MESSAGE: &str = "编码后图片大小上限必须大于 0 字节";
const SIZE_LIMIT_MESSAGE: &str = "编码后的图片超过大小上限，请调整上传上限或缩小图片";
const ENCODE_FAILED_MESSAGE: &str = "图片编码失败";

/// 已编码的截图：完整 PNG、缩略 PNG 与原始像素尺寸。
#[derive(Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub thumbnail: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

// 错误断言和诊断中也不能打印图片原始数据。
impl std::fmt::Debug for Screenshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screenshot")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("png_bytes", &self.png.len())
            .field("thumbnail_bytes", &self.thumbnail.len())
            .finish()
    }
}

/// 把一张 PNG、TIFF 或 JPEG 转为清理元数据后的 PNG 及不超过 360×180 的缩略图。
///
/// 输入不超过 64 MiB、像素不超过 4000 万；上传用的 PNG 不超过 `max_output_bytes`。
/// 整个过程估算并限制在 256 MiB 内存预算内。
pub fn encode_image(input: Vec<u8>, max_output_bytes: u64) -> Result<Screenshot, String> {
    if max_output_bytes == 0 {
        return Err(ZERO_OUTPUT_LIMIT_MESSAGE.to_string());
    }
    let input_bytes = input.capacity() as u64;
    if input.len() as u64 > MAX_INPUT_BYTES {
        return Err(INPUT_TOO_LARGE_MESSAGE.to_string());
    }
    if input_bytes > MEMORY_BUDGET_BYTES {
        return Err(MEMORY_BUDGET_MESSAGE.into());
    }
    if input.is_empty() {
        return Err(EMPTY_INPUT_MESSAGE.to_string());
    }

    let format = image::guess_format(&input).map_err(|_| UNKNOWN_FORMAT_MESSAGE.to_string())?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Tiff
    ) {
        return Err(UNSUPPORTED_FORMAT_MESSAGE.to_string());
    }

    // PNG 在构造解码器时就绑定内部上限，预检和正文解码共用这个实例。
    let mut reader = ImageReader::with_format(Cursor::new(input), format);
    reader.limits(memory_limits(MAX_INPUT_BYTES));
    let mut decoder = reader.into_decoder().map_err(map_decode_error)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(INVALID_DIMENSIONS_MESSAGE.into());
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(PIXEL_LIMIT_MESSAGE.into());
    }

    let decoded = decoder.total_bytes();
    let working = match decoder.color_type() {
        ColorType::Rgb32F => pixels * 6,
        ColorType::Rgba32F => pixels * 8,
        _ => decoded,
    };
    // JPEG 解码器保留压缩内容，渐进式解码还可能保留整图的分量系数。
    // TIFF 需要中间平面缓冲；PNG 的内部分配已由构造时的上限约束。
    let scratch = match format {
        ImageFormat::Jpeg => input_bytes + decoded * 2,
        ImageFormat::Tiff => decoded,
        _ => MAX_INPUT_BYTES,
    };
    let decode_room = MEMORY_BUDGET_BYTES.saturating_sub(input_bytes + decoded);
    let conversion = if decoded != working {
        decoded + working
    } else {
        decoded
    };
    if scratch > decode_room || conversion >= MEMORY_BUDGET_BYTES {
        return Err(MEMORY_BUDGET_MESSAGE.into());
    }
    decoder
        .set_limits(memory_limits(decode_room))
        .map_err(map_decode_error)?;

    let (tw, th) = thumbnail_dimensions(width, height);
    // 预留缩略像素、缩略输出、逐行滤波缓冲及压缩器。Vec 扩容时新旧分配可能同时存在。
    let thumbnail_room = u64::from(tw) * u64::from(th) * 8;
    let fixed =
        working + thumbnail_room + ENCODER_WORKING_BYTES + 6 * (working / u64::from(height));
    let output_room = MEMORY_BUDGET_BYTES.saturating_sub(fixed);
    if output_room == 0 {
        return Err(MEMORY_BUDGET_MESSAGE.into());
    }

    let decoded = DynamicImage::from_decoder(decoder).map_err(map_decode_error)?;
    if (decoded.width(), decoded.height()) != (width, height) {
        return Err(DECODE_SIZE_MISMATCH_MESSAGE.into());
    }
    // 解码器及压缩输入已释放。PNG 支持整数通道，浮点 TIFF 以 16 位保留透明度。
    let image = match decoded.color() {
        ColorType::Rgb32F => DynamicImage::ImageRgb16(decoded.into_rgb16()),
        ColorType::Rgba32F => DynamicImage::ImageRgba16(decoded.into_rgba16()),
        _ => decoded,
    };
    let thumbnail = {
        let scaled = ((tw, th) != (width, height)).then(|| image.thumbnail_exact(tw, th));
        encode_png(
            scaled.as_ref().unwrap_or(&image),
            output_room / 2,
            MEMORY_ENCODE_MESSAGE,
        )?
    };
    let available = output_room.saturating_sub(thumbnail.capacity() as u64) / 2;
    let png = if available < max_output_bytes {
        encode_png(&image, available, MEMORY_ENCODE_MESSAGE)?
    } else {
        encode_png(&image, max_output_bytes, SIZE_LIMIT_MESSAGE)?
    };

    Ok(Screenshot {
        png,
        thumbnail,
        width,
        height,
    })
}

#[allow(clippy::field_reassign_with_default)]
fn memory_limits(max_alloc: u64) -> Limits {
    let mut limits = Limits::default();
    limits.max_alloc = Some(max_alloc);
    limits
}

fn map_decode_error(error: ImageError) -> String {
    match error {
        ImageError::Limits(_) => DECODE_LIMITS_MESSAGE.to_string(),
        ImageError::Unsupported(_) => UNSUPPORTED_FORMAT_MESSAGE.to_string(),
        ImageError::Decoding(_) | ImageError::IoError(_) => DECODE_FAILED_MESSAGE.to_string(),
        _ => DECODE_GENERIC_MESSAGE.to_string(),
    }
}

fn thumbnail_dimensions(width: u32, height: u32) -> (u32, u32) {
    let max_width = u64::from(THUMBNAIL_MAX_WIDTH);
    let max_height = u64::from(THUMBNAIL_MAX_HEIGHT);
    let w = u64::from(width);
    let h = u64::from(height);
    if w <= max_width && h <= max_height {
        return (width, height);
    }
    let (scaled_width, scaled_height) = if w * max_height > h * max_width {
        let scaled_height = (h * max_width + w / 2) / w;
        (max_width, scaled_height)
    } else {
        let scaled_width = (w * max_height + h / 2) / h;
        (scaled_width, max_height)
    };
    (
        scaled_width.clamp(1, max_width) as u32,
        scaled_height.clamp(1, max_height) as u32,
    )
}

fn encode_png(
    image: &DynamicImage,
    limit_bytes: u64,
    limit_message: &str,
) -> Result<Vec<u8>, String> {
    let mut output = BoundedBuffer::new(limit_bytes as usize);
    let result = write_png(image, &mut output);
    if output.exceeded {
        return Err(limit_message.into());
    }
    result.map_err(|_| ENCODE_FAILED_MESSAGE.to_string())?;
    Ok(output.data)
}

// 分行编码，避免先在内存中生成一份完整压缩结果；必须显式检查 IEND 和 flush。
// 只拷贝像素，原始图片的元数据不会进入分享结果。
fn write_png(image: &DynamicImage, output: &mut BoundedBuffer) -> Result<(), png::EncodingError> {
    use png::ColorType as PngColor;
    let format = image.color();
    let color = match format {
        ColorType::L8 | ColorType::L16 => PngColor::Grayscale,
        ColorType::La8 | ColorType::La16 => PngColor::GrayscaleAlpha,
        ColorType::Rgb8 | ColorType::Rgb16 => PngColor::Rgb,
        ColorType::Rgba8 | ColorType::Rgba16 => PngColor::Rgba,
        _ => return Err(io::Error::other("PNG 不支持该像素类型").into()),
    };
    let sixteen = format.bytes_per_pixel() != format.channel_count();
    let mut encoder = png::Encoder::new(output, image.width(), image.height());
    encoder.set_color(color);
    encoder.set_depth(if sixteen {
        png::BitDepth::Sixteen
    } else {
        png::BitDepth::Eight
    });
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    if sixteen && cfg!(target_endian = "little") {
        let row_bytes = image.width() as usize * format.bytes_per_pixel() as usize;
        let mut row = vec![0; row_bytes];
        for pixels in image.as_bytes().chunks_exact(row_bytes) {
            row.copy_from_slice(pixels);
            for sample in row.as_chunks_mut::<2>().0 {
                sample.swap(0, 1);
            }
            stream.write_all(&row)?;
        }
    } else {
        stream.write_all(image.as_bytes())?;
    }
    stream.finish()?;
    writer.finish()
}

struct BoundedBuffer {
    data: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl BoundedBuffer {
    fn new(limit: usize) -> Self {
        Self {
            data: Vec::new(),
            limit,
            exceeded: false,
        }
    }
}

impl Write for BoundedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.data.len().saturating_add(buf.len()) > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("encoded image exceeds output limit"));
        }
        let needed = self.data.len() + buf.len();
        if needed > self.data.capacity() {
            let target = self
                .data
                .capacity()
                .saturating_mul(2)
                .max(needed)
                .min(self.limit);
            let extra = target.saturating_sub(self.data.len());
            if self.data.try_reserve_exact(extra).is_err() {
                return Err(io::Error::other("failed to allocate encoded image buffer"));
            }
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use image::codecs::tiff::TiffEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    const EXIF_MARKER: &[u8] = b"ExifMarkerDoNotCopy123456";

    fn png_bytes(image: &DynamicImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        let encoder = PngEncoder::new(&mut bytes);
        encoder
            .write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                image.color().into(),
            )
            .expect("encode fixture png");
        bytes
    }

    fn jpeg_bytes(image: &RgbImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
        encoder
            .set_exif_metadata(EXIF_MARKER.to_vec())
            .expect("set fixture exif");
        encoder
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgb8,
            )
            .expect("encode fixture jpeg");
        bytes
    }

    fn tiff_bytes(image: &RgbaImage) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        TiffEncoder::new(&mut cursor)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgba8,
            )
            .expect("encode fixture tiff");
        cursor.into_inner()
    }

    fn patch_png_dimensions(mut png: Vec<u8>, width: u32, height: u32) -> Vec<u8> {
        assert_eq!(&png[12..16], b"IHDR");
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    #[test]
    fn png_keeps_dimensions_and_transparency() {
        let mut source = RgbaImage::new(400, 200);
        for (x, _y, pixel) in source.enumerate_pixels_mut() {
            *pixel = if x < 200 {
                Rgba([255, 0, 0, 0])
            } else {
                Rgba([0, 128, 255, 255])
            };
        }
        let input = png_bytes(&DynamicImage::ImageRgba8(source));
        let shot = encode_image(input, 4 * 1024 * 1024).expect("encode png");

        assert_eq!((shot.width, shot.height), (400, 200));
        assert!(shot.png.starts_with(&PNG_SIGNATURE));
        assert!(shot.thumbnail.starts_with(&PNG_SIGNATURE));

        let full = image::load_from_memory(&shot.png).expect("decode output png");
        assert_eq!((full.width(), full.height()), (400, 200));
        assert_eq!(full.color(), ColorType::Rgba8);
        let rgba = full.to_rgba8();
        assert_eq!(rgba.get_pixel(0, 0), &Rgba([255, 0, 0, 0]));
        assert_eq!(rgba.get_pixel(399, 199), &Rgba([0, 128, 255, 255]));

        let thumb = image::load_from_memory(&shot.thumbnail).expect("decode thumbnail png");
        assert_eq!((thumb.width(), thumb.height()), (360, 180));
        assert_eq!(thumb.color(), ColorType::Rgba8);
        let thumb_rgba = thumb.to_rgba8();
        assert_eq!(thumb_rgba.get_pixel(0, 0).0[3], 0);
        assert_eq!(thumb_rgba.get_pixel(359, 179).0[3], 255);
    }

    #[test]
    fn jpeg_is_detected_and_metadata_is_dropped() {
        let source =
            RgbImage::from_fn(200, 100, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 80]));
        let input = jpeg_bytes(&source);
        let shot = encode_image(input, 4 * 1024 * 1024).expect("encode jpeg");

        assert_eq!((shot.width, shot.height), (200, 100));
        assert!(shot.png.starts_with(&PNG_SIGNATURE));
        assert!(shot.thumbnail.starts_with(&PNG_SIGNATURE));
        assert!(
            !shot
                .png
                .windows(EXIF_MARKER.len())
                .any(|w| w == EXIF_MARKER)
        );

        let full = image::load_from_memory(&shot.png).expect("decode output png");
        assert_eq!((full.width(), full.height()), (200, 100));
        let thumb = image::load_from_memory(&shot.thumbnail).expect("decode thumbnail");
        assert_eq!((thumb.width(), thumb.height()), (200, 100));
    }

    #[test]
    fn tiff_with_alpha_is_transcoded_to_png() {
        let mut source = RgbaImage::from_pixel(64, 32, Rgba([10, 20, 30, 255]));
        source.put_pixel(3, 4, Rgba([9, 8, 7, 0]));
        let input = tiff_bytes(&source);
        let shot = encode_image(input, 4 * 1024 * 1024).expect("encode tiff");

        assert_eq!((shot.width, shot.height), (64, 32));
        assert!(shot.png.starts_with(&PNG_SIGNATURE));
        let decoded = image::load_from_memory(&shot.png).expect("decode output png");
        assert_eq!(decoded.color(), ColorType::Rgba8);
        assert_eq!(decoded.to_rgba8().get_pixel(3, 4), &Rgba([9, 8, 7, 0]));
    }

    #[test]
    fn thumbnail_fits_bounds_without_upscaling() {
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(1200, 100, Rgb([1, 2, 3])));
        let shot = encode_image(png_bytes(&wide), 4 * 1024 * 1024).expect("encode wide");
        let thumb = image::load_from_memory(&shot.thumbnail).expect("decode wide thumbnail");
        assert_eq!((thumb.width(), thumb.height()), (360, 30));

        let tall = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 1200, Rgb([1, 2, 3])));
        let shot = encode_image(png_bytes(&tall), 4 * 1024 * 1024).expect("encode tall");
        let thumb = image::load_from_memory(&shot.thumbnail).expect("decode tall thumbnail");
        assert_eq!((thumb.width(), thumb.height()), (15, 180));
    }

    #[test]
    fn rejects_images_over_pixel_limit_before_decoding() {
        let base = png_bytes(&DynamicImage::new_rgb8(1, 1));
        let input = patch_png_dimensions(base, 7_000, 6_000);
        let err = encode_image(input, 4 * 1024 * 1024).unwrap_err();
        assert!(err.contains("4000 万像素"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_input_over_64_mib() {
        let mut input = vec![0u8; 64 * 1024 * 1024];
        input.push(0);
        let err = encode_image(input, 4 * 1024 * 1024).unwrap_err();
        assert!(err.contains("64 MiB"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_unsupported_and_corrupt_input() {
        let gif = b"GIF89a\x01\x00\x01\x00".to_vec();
        let err = encode_image(gif, 1024).unwrap_err();
        assert!(
            err.contains("仅支持 PNG、TIFF 或 JPEG"),
            "unexpected error: {err}"
        );

        let text = b"not an image".to_vec();
        let err = encode_image(text, 1024).unwrap_err();
        assert!(
            err.contains("仅支持 PNG、TIFF 或 JPEG"),
            "unexpected error: {err}"
        );

        let mut broken = png_bytes(&DynamicImage::new_rgb8(4, 4));
        broken.truncate(24);
        let err = encode_image(broken, 1024).unwrap_err();
        assert!(
            err.contains("损坏") || err.contains("解码"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn enforces_encoded_output_limit() {
        let source = RgbImage::from_fn(120, 80, |x, y| Rgb([(x * 2) as u8, (y * 3) as u8, 64]));
        let input = png_bytes(&DynamicImage::ImageRgb8(source));
        let shot = encode_image(input.clone(), 4 * 1024 * 1024).expect("baseline encode");
        let exact = shot.png.len() as u64;

        let limited = encode_image(input.clone(), exact).expect("exact limit should pass");
        assert_eq!(limited.png, shot.png);

        for cap in [1, 31, exact / 2, exact - 12, exact - 1] {
            let err = encode_image(input.clone(), cap).unwrap_err();
            assert!(err.contains("大小上限"), "unexpected error: {err}");
        }

        let err = encode_image(input, 0).unwrap_err();
        assert!(err.contains("大于 0"), "unexpected error: {err}");
    }

    #[test]
    fn sixteen_bit_transparency_round_trips_both_sizes() {
        let source = DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
            400,
            200,
            Rgba([0x1524, 0x32c5, 0x714f, 0x9876]),
        ));
        let shot = encode_image(png_bytes(&source), u64::MAX).unwrap();
        for bytes in [shot.png, shot.thumbnail] {
            let png = image::load_from_memory(&bytes).unwrap().into_rgba16();
            assert_eq!(png.get_pixel(0, 0), &Rgba([0x1524, 0x32c5, 0x714f, 0x9876]));
        }
    }

    #[test]
    fn excessive_decode_and_row_storage_are_rejected_before_allocation() {
        let base = png_bytes(&DynamicImage::new_rgba8(1, 1));
        let wide = patch_png_dimensions(base, 12_000_000, 1);
        let reason = encode_image(wide, u64::MAX).unwrap_err();
        assert!(reason.contains("内存"), "{reason}");
        let base = png_bytes(&DynamicImage::new_rgba16(1, 1));
        let deep = patch_png_dimensions(base, 8000, 5000);
        let reason = encode_image(deep, u64::MAX).unwrap_err();
        assert!(reason.contains("内存"), "{reason}");
    }
}
