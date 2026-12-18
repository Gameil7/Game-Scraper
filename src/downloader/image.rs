//! Validation of downloaded image data. Only the content is trusted, never the
//! URL or the server's claims, so the file extension comes from here.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Avif,
    Mp4,
    Webm,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Gif => "gif",
            ImageFormat::Webp => "webp",
            ImageFormat::Avif => "avif",
            ImageFormat::Mp4 => "mp4",
            ImageFormat::Webm => "webm",
        }
    }
}

/// Smallest size any of the supported formats can have while still being an image.
const MIN_BYTES: usize = 20;

/// Identifies the format from the file signature and checks that the data
/// is not cut off (end markers, and the size field for WebP).
pub fn validate(bytes: &[u8]) -> Result<ImageFormat, String> {
    check(bytes, false)
}

/// Like [`validate`], but also accepts MP4 and WebM videos (developer media).
pub fn validate_media(bytes: &[u8]) -> Result<ImageFormat, String> {
    check(bytes, true)
}

fn check(bytes: &[u8], allow_video: bool) -> Result<ImageFormat, String> {
    if bytes.len() < MIN_BYTES {
        return Err(if bytes.is_empty() {
            "the file is empty".into()
        } else {
            "the file is too small to be an image".into()
        });
    }
    let format = detect(bytes)
        .filter(|f| allow_video || !matches!(f, ImageFormat::Mp4 | ImageFormat::Webm))
        .ok_or(if allow_video {
            "the data is not a PNG, JPEG, GIF, WebP, AVIF, MP4 or WebM file"
        } else {
            "the data is not a PNG, JPEG, GIF, WebP or AVIF image"
        })?;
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
        // ISO-BMFF files are a sequence of boxes; the sizes must add up exactly.
        ImageFormat::Avif | ImageFormat::Mp4 => boxes_complete(bytes),
        // WebM is open-ended (streams, unknown sizes); the signature and size are what we can check.
        ImageFormat::Webm => bytes.len() >= 64,
    };
    if complete {
        Ok(format)
    } else {
        Err("the image data is incomplete".into())
    }
}

/// True when the top-level boxes exactly fill the data.
fn boxes_complete(bytes: &[u8]) -> bool {
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(head) = bytes.get(pos..pos + 8) else {
            // Trailing zero padding is tolerated.
            return bytes[pos..].iter().all(|b| *b == 0);
        };
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let size = match size32 {
            0 => bytes.len() - pos, // box runs to the end of the file
            1 => match bytes.get(pos + 8..pos + 16) {
                Some(b) => u64::from_be_bytes(b.try_into().unwrap_or([0; 8])) as usize,
                None => return false,
            },
            n => n,
        };
        if size < 8 || pos.checked_add(size).is_none_or(|end| end > bytes.len()) {
            return false;
        }
        pos += size;
    }
    true
}

fn is_video_brand(brand: &[u8]) -> bool {
    matches!(
        brand,
        b"isom"
            | b"iso2"
            | b"iso4"
            | b"iso5"
            | b"iso6"
            | b"mp41"
            | b"mp42"
            | b"avc1"
            | b"M4V "
            | b"M4VH"
            | b"dash"
            | b"msdh"
            | b"f4v "
    )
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
    } else if bytes[4..8] == *b"ftyp" {
        match &bytes[8..12] {
            b"avif" | b"avis" => Some(ImageFormat::Avif),
            brand if is_video_brand(brand) => Some(ImageFormat::Mp4),
            _ => None,
        }
    } else if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(ImageFormat::Webm)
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

    fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 16];
        v.extend_from_slice(b"ftyp");
        v.extend_from_slice(brand);
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(&[0, 0, 0, 12]);
        v.extend_from_slice(b"mdat");
        v.extend_from_slice(&[1, 2, 3, 4]);
        v
    }

    pub fn avif() -> Vec<u8> {
        ftyp(b"avif")
    }

    pub fn mp4() -> Vec<u8> {
        ftyp(b"isom")
    }

    pub fn webm() -> Vec<u8> {
        let mut v = vec![0x1A, 0x45, 0xDF, 0xA3, 0x84, 0x42, 0x82, 0x84];
        v.extend_from_slice(&[0x77; 64]);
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
    fn avif_is_an_image_but_video_only_counts_as_media() {
        assert_eq!(validate(&samples::avif()), Ok(ImageFormat::Avif));
        assert_eq!(validate_media(&samples::mp4()), Ok(ImageFormat::Mp4));
        assert_eq!(validate_media(&samples::webm()), Ok(ImageFormat::Webm));
        assert_eq!(validate_media(&samples::png()), Ok(ImageFormat::Png));
        assert!(validate(&samples::mp4()).is_err());
        assert!(validate(&samples::webm()).is_err());
        let avif = samples::avif();
        assert!(
            validate(&avif[..avif.len() - 3])
                .unwrap_err()
                .contains("incomplete")
        );
        let mp4 = samples::mp4();
        assert!(
            validate_media(&mp4[..mp4.len() - 1])
                .unwrap_err()
                .contains("incomplete")
        );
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
