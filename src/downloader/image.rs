//! Validation of downloaded image data. Only the content is trusted, never the
//! URL or the server's claims, so the file extension comes from here.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Gif => "gif",
            ImageFormat::Webp => "webp",
        }
    }
}

/// Smallest size any of the supported formats can have while still being an image.
const MIN_BYTES: usize = 20;

/// Identifies the format from the file signature and checks that the data
/// is not cut off (end markers, and the size field for WebP).
pub fn validate(bytes: &[u8]) -> Result<ImageFormat, String> {
    if bytes.len() < MIN_BYTES {
        return Err(if bytes.is_empty() {
            "the file is empty".into()
        } else {
            "the file is too small to be an image".into()
        });
    }
    let format = detect(bytes).ok_or("the data is not a PNG, JPEG, GIF or WebP image")?;
    let complete = match format {
        ImageFormat::Png => bytes[bytes.len().saturating_sub(12)..]
            .windows(4)
            .any(|w| w == b"IEND"),
        ImageFormat::Jpeg => {
            // Some encoders pad the end with zero bytes.
            let end = bytes.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
            bytes[..end].ends_with(&[0xFF, 0xD9])
        }
        ImageFormat::Gif => bytes.last() == Some(&0x3B),
        ImageFormat::Webp => {
            let declared = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
            declared + 8 == bytes.len()
        }
    };
    if complete {
        Ok(format)
    } else {
        Err("the image data is incomplete".into())
    }
}

fn detect(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.starts_with(b"RIFF") && bytes[8..].starts_with(b"WEBP") {
        Some(ImageFormat::Webp)
    } else {
        None
    }
}

/// Minimal valid-looking sample files for tests (signatures and end markers only).
#[cfg(test)]
pub mod samples {
    pub fn png() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        v.extend_from_slice(&[
            0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15,
            0xC4, 0x89,
        ]);
        v.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
        v
    }

    pub fn jpeg() -> Vec<u8> {
        let mut v = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0,
        ];
        v.extend_from_slice(&[0xFF, 0xD9]);
        v
    }

    pub fn gif() -> Vec<u8> {
        let mut v = b"GIF89a".to_vec();
        v.extend_from_slice(&[
            1, 0, 1, 0, 0, 0, 0, 0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0,
        ]);
        v.push(0x3B);
        v
    }

    pub fn webp() -> Vec<u8> {
        let mut v = b"RIFF".to_vec();
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(b"WEBPVP8 ");
        v.extend_from_slice(&[0; 16]);
        let size = (v.len() - 8) as u32;
        v[4..8].copy_from_slice(&size.to_le_bytes());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_complete_images_of_each_format() {
        assert_eq!(validate(&samples::png()), Ok(ImageFormat::Png));
        assert_eq!(validate(&samples::jpeg()), Ok(ImageFormat::Jpeg));
        assert_eq!(validate(&samples::gif()), Ok(ImageFormat::Gif));
        assert_eq!(validate(&samples::webp()), Ok(ImageFormat::Webp));
        let mut padded = samples::jpeg();
        padded.extend_from_slice(&[0, 0, 0]);
        assert_eq!(
            validate(&padded),
            Ok(ImageFormat::Jpeg),
            "zero padding after the end marker is fine"
        );
    }

    #[test]
    fn extensions_match_the_format() {
        assert_eq!(ImageFormat::Jpeg.extension(), "jpg");
        assert_eq!(ImageFormat::Png.extension(), "png");
        assert_eq!(ImageFormat::Gif.extension(), "gif");
        assert_eq!(ImageFormat::Webp.extension(), "webp");
    }

    #[test]
    fn rejects_non_images() {
        let html = b"<!DOCTYPE html><html><body>Not found</body></html>".to_vec();
        assert!(validate(&html).is_err());
        assert!(validate(b"").unwrap_err().contains("empty"));
        assert!(validate(b"GIF89").unwrap_err().contains("too small"));
        assert!(validate(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>").is_err());
        assert!(validate(&[0u8; 64]).is_err());
    }

    #[test]
    fn rejects_truncated_images() {
        let png = samples::png();
        assert!(
            validate(&png[..png.len() - 6])
                .unwrap_err()
                .contains("incomplete")
        );
        let jpeg = samples::jpeg();
        assert!(
            validate(&jpeg[..jpeg.len() - 2])
                .unwrap_err()
                .contains("incomplete")
        );
        let gif = samples::gif();
        assert!(
            validate(&gif[..gif.len() - 1])
                .unwrap_err()
                .contains("incomplete")
        );
        let webp = samples::webp();
        assert!(
            validate(&webp[..webp.len() - 4])
                .unwrap_err()
                .contains("incomplete")
        );
    }
}
