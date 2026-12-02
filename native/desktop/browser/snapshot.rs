use anyhow::Result;
use wry::WebView;

#[cfg(target_os = "macos")]
fn capture(view: &WebView, reply: impl Fn(Result<Vec<u8>>) + 'static) -> Result<()> {
    use anyhow::{Context, anyhow};
    use block2::RcBlock;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use wry::WebViewExtMacOS;
    let block = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let bytes = if let Some(error) = unsafe { error.as_ref() } {
            Err(anyhow!("{}", error.localizedDescription()))
        } else {
            unsafe { image.as_ref() }
                .and_then(|img| img.TIFFRepresentation())
                .map(|data| data.to_vec())
                .context("WebKit returned an empty snapshot")
        };
        reply(bytes);
    });
    unsafe {
        view.webview()
            .takeSnapshotWithConfiguration_completionHandler(None, &block);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn capture(view: &WebView, reply: impl Fn(Result<Vec<u8>>) + 'static) -> Result<()> {
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    use wry::WebViewExtUnix;
    view.webview().snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        None::<&webkit2gtk::gio::Cancellable>,
        move |surface| {
            reply((|| {
                let surface = surface?;
                let mut png = Vec::new();
                surface.write_to_png(&mut png)?;
                Ok(png)
            })());
        },
    );
    Ok(())
}

#[cfg(windows)]
fn capture(view: &WebView, reply: impl Fn(Result<Vec<u8>>) + 'static) -> Result<()> {
    use anyhow::ensure;
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use windows::Win32::System::Com::{
        STREAM_SEEK_END, STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal,
    };
    use wry::WebViewExtWindows;
    let stream = unsafe { CreateStreamOnHGlobal(Default::default(), true)? };
    let reader = stream.clone();
    let callback = CapturePreviewCompletedHandler::create(Box::new(move |status| {
        reply((|| {
            status?;
            let mut len = 0;
            unsafe {
                reader.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
                reader.Seek(0, STREAM_SEEK_SET, None)?;
            }
            let size = u32::try_from(len)?;
            let mut png = vec![0u8; size as usize];
            let mut read = 0;
            unsafe {
                reader
                    .Read(png.as_mut_ptr().cast(), size, Some(&mut read))
                    .ok()?;
            }
            ensure!(read == size && read > 0, "Incomplete WebView2 snapshot");
            Ok(png)
        })());
        Ok(())
    }));
    unsafe {
        view.webview().CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &callback,
        )?;
    }
    Ok(())
}

/// Native callbacks return platform image bytes on the UI thread. Decode and
/// hand off each frame off-thread, before either rendering or encoding it.
pub(super) fn read(
    view: &WebView,
    done: impl Fn(Result<image::DynamicImage>) + Send + Sync + 'static,
) -> Result<()> {
    let done = std::sync::Arc::new(done);
    capture(view, move |bytes| {
        let report = done.clone();
        let decode = move || {
            let result = bytes.and_then(|bytes| {
                let reader =
                    image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()?;
                let (w, h) = reader.into_dimensions()?;
                anyhow::ensure!(
                    w > 0
                        && h > 0
                        && u64::from(w) * u64::from(h)
                            <= crate::clipboard::MAX_BITMAP_BYTES as u64 / 4,
                    "Unsupported browser snapshot dimensions"
                );
                Ok(image::load_from_memory(&bytes)?)
            });
            report(result);
        };
        if let Err(err) = std::thread::Builder::new()
            .name("pi-browser-snapshot".into())
            .spawn(decode)
        {
            done(Err(err.into()));
        }
    })
}
