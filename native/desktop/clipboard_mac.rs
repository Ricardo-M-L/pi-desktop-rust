use super::clipboard_html::{ClipboardImage, MAX_IMAGE_BYTES};
use anyhow::{Result, ensure};
use image::ImageFormat;
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSPasteboard;

#[cfg(not(test))]
pub fn platform_image() -> Result<Option<ClipboardImage>> {
    autoreleasepool(|_| read_image(&NSPasteboard::generalPasteboard()))
}

fn read_image(board: &NSPasteboard) -> Result<Option<ClipboardImage>> {
    let revision = board.changeCount();
    let Some(types) = board.types() else {
        return Ok(None);
    };
    // Follow the publisher's representation order. Fetch bytes only for a supported
    // compressed representation, so an accompanying TIFF never gets expanded to RGBA here.
    for i in 0..types.count() {
        let uti = types.objectAtIndex(i);
        let format = match uti.to_string().as_str() {
            "public.png" | "image/png" => ImageFormat::Png,
            "public.jpeg" | "image/jpeg" => ImageFormat::Jpeg,
            "org.webmproject.webp" | "public.webp" | "image/webp" => ImageFormat::WebP,
            "com.compuserve.gif" | "image/gif" => ImageFormat::Gif,
            "com.microsoft.bmp" | "image/bmp" => ImageFormat::Bmp,
            _ => continue,
        };
        let Some(data) = board.dataForType(&uti) else {
            continue;
        };
        ensure!(
            data.length() <= MAX_IMAGE_BYTES,
            "Clipboard image exceeds 8 MiB"
        );
        ensure!(
            revision == board.changeCount(),
            "Clipboard changed while reading the image"
        );
        return ClipboardImage::from_bytes(data.to_vec(), format).map(Some);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSData, NSString};
    use std::io::Cursor;

    struct PrivateBoard(Retained<NSPasteboard>);

    impl PrivateBoard {
        fn new() -> Self {
            let name =
                NSString::from_str(&format!("dev.pi.desktop.fixture.{}", uuid::Uuid::new_v4()));
            Self(NSPasteboard::pasteboardWithName(&name))
        }
        fn replace(&self, name: &str, bytes: &[u8]) {
            let name = NSString::from_str(name);
            let types = NSArray::from_slice(&[&*name]);
            // There is no delayed-data owner. All bytes are supplied directly below.
            unsafe { self.0.declareTypes_owner(&types, None) };
            assert!(
                self.0
                    .setData_forType(Some(&NSData::with_bytes(bytes)), &name)
            );
        }
    }

    impl Drop for PrivateBoard {
        fn drop(&mut self) {
            // Release this unique test pasteboard on the pasteboard server.
            let _: () = unsafe { objc2::msg_send![&*self.0, releaseGlobally] };
        }
    }

    #[test]
    fn private_pasteboard_preserves_compressed_image_representations() {
        autoreleasepool(|_| {
            let board = PrivateBoard::new();
            board.replace("public.utf8-plain-text", b"text only");
            assert!(read_image(&board.0).unwrap().is_none());
            let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(2, 1));
            for (uti, format) in [
                ("public.png", ImageFormat::Png),
                ("public.jpeg", ImageFormat::Jpeg),
                ("org.webmproject.webp", ImageFormat::WebP),
                ("com.compuserve.gif", ImageFormat::Gif),
                ("com.microsoft.bmp", ImageFormat::Bmp),
            ] {
                let mut writer = Cursor::new(Vec::new());
                image.write_to(&mut writer, format).unwrap();
                let bytes = writer.into_inner();
                board.replace(uti, &bytes);
                let revision = board.0.changeCount();
                let picked = read_image(&board.0).unwrap().unwrap();
                assert_eq!(picked.bytes, bytes);
                assert_eq!(picked.mime, format.to_mime_type());
                assert_eq!(board.0.changeCount(), revision);
            }
        });
    }

    #[test]
    fn private_pasteboard_checks_sizes_and_declared_types() {
        autoreleasepool(|_| {
            let board = PrivateBoard::new();
            board.replace("public.jpeg", b"\x89PNG\r\n\x1a\n");
            assert!(
                read_image(&board.0)
                    .unwrap_err()
                    .to_string()
                    .contains("type")
            );
            board.replace("public.png", &vec![1; MAX_IMAGE_BYTES + 1]);
            assert!(
                read_image(&board.0)
                    .unwrap_err()
                    .to_string()
                    .contains("8 MiB")
            );
        });
    }
}
