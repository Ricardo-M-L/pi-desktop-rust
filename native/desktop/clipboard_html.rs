use anyhow::{Context, Result, bail, ensure};
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    read::DecoderReader,
};
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
};
use image::ImageFormat;
use std::{
    cell::{Cell, RefCell},
    io::{self, Read},
};

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENCODED: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
const CHUNK: usize = 16 * 1024;
// Bound the tokenizer's in-progress attribute/comment, including room for folded base64.
// Text and completed tags outside the image are discarded as the input is fed.
const MAX_TOKEN_INPUT: usize = MAX_ENCODED * 2 + CHUNK;
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Debug)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub extension: &'static str,
}

fn whitespace(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{feff}'
}

pub fn meaningful_plain(text: &str) -> bool {
    text.chars().any(|ch| ch != '\u{200b}' && !whitespace(ch))
}

struct Unfolded<'a>(std::str::Chars<'a>);

impl Read for Unfolded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut len = 0;
        while len < buf.len() {
            let Some(ch) = self.0.next() else { break };
            if whitespace(ch) {
                continue;
            }
            if !ch.is_ascii() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid base64 character",
                ));
            }
            buf[len] = ch as u8;
            len += 1;
        }
        Ok(len)
    }
}

fn decode_image(src: &str) -> Result<Option<ClipboardImage>> {
    let src = src.trim_matches(whitespace);
    let Some(header_end) = src.find(',') else {
        return Ok(None);
    };
    let header = &src[..header_end];
    if !header
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return Ok(None);
    }
    let spec = &header[5..];
    let Some((params, encoding)) = spec.rsplit_once(';') else {
        return Ok(None);
    };
    if !encoding.eq_ignore_ascii_case("base64") {
        return Ok(None);
    }
    let name = params.split(';').next().unwrap_or("");
    if !name
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
    {
        return Ok(None);
    }
    let format = match &name.as_bytes()[6..] {
        s if s.eq_ignore_ascii_case(b"png") => ImageFormat::Png,
        s if s.eq_ignore_ascii_case(b"jpeg") || s.eq_ignore_ascii_case(b"jpg") => ImageFormat::Jpeg,
        s if s.eq_ignore_ascii_case(b"gif") => ImageFormat::Gif,
        s if s.eq_ignore_ascii_case(b"webp") => ImageFormat::WebP,
        s if s.eq_ignore_ascii_case(b"bmp") => ImageFormat::Bmp,
        _ => bail!("Unsupported clipboard image type"),
    };
    let payload = &src[header_end + 1..];
    let mut encoded = 0usize;
    let mut padding = 0usize;
    for ch in payload.chars().filter(|ch| !whitespace(*ch)) {
        if ch == '=' {
            padding += 1;
        } else {
            ensure!(
                padding == 0 && ch.is_ascii(),
                "Invalid clipboard image base64"
            );
        }
        encoded += 1;
        ensure!(encoded <= MAX_ENCODED, "Clipboard image exceeds 8 MiB");
    }
    if encoded == 0 {
        return Ok(None);
    }
    ensure!(
        padding <= 2 && encoded % 4 != 1,
        "Invalid clipboard image base64"
    );
    let decoded = (encoded * 3 / 4)
        .checked_sub(padding)
        .context("Invalid clipboard image base64")?;
    ensure!(decoded <= MAX_IMAGE_BYTES, "Clipboard image exceeds 8 MiB");
    let mut bytes = vec![0; decoded];
    if payload.len() == encoded {
        let len = BASE64
            .decode_slice(payload, &mut bytes)
            .context("Invalid clipboard image base64")?;
        ensure!(len == decoded, "Invalid clipboard image length");
    } else {
        let mut decoder = DecoderReader::new(Unfolded(payload.chars()), &BASE64);
        decoder
            .read_exact(&mut bytes)
            .context("Invalid clipboard image base64")?;
        ensure!(
            decoder.read(&mut [0])? == 0,
            "Invalid clipboard image length"
        );
    }
    Ok(Some(ClipboardImage::from_bytes(bytes, format)?))
}

impl ClipboardImage {
    pub(crate) fn from_bytes(bytes: Vec<u8>, expected: ImageFormat) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_IMAGE_BYTES,
            "Clipboard image exceeds 8 MiB"
        );
        ensure!(
            image::guess_format(&bytes).ok() == Some(expected),
            "Clipboard image type does not match its data"
        );
        let extension = match expected {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Gif => "gif",
            ImageFormat::WebP => "webp",
            ImageFormat::Bmp => "bmp",
            _ => bail!("Unsupported clipboard image type"),
        };
        Ok(Self {
            bytes,
            mime: expected.to_mime_type(),
            extension,
        })
    }
}

#[derive(Default)]
struct FirstImage {
    result: RefCell<Option<Result<Option<ClipboardImage>>>>,
    template_depth: Cell<usize>,
    progressed: Cell<bool>,
}

impl TokenSink for FirstImage {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        use TokenSinkResult::{Continue, RawData};
        if !matches!(token, Token::ParseError(_)) {
            self.progressed.set(true);
        }
        let Token::TagToken(tag) = token else {
            return Continue;
        };
        if self.result.borrow().is_some() {
            return Continue;
        }
        let name = tag.name.as_ref();
        if tag.kind == TagKind::EndTag {
            if name == "template" {
                self.template_depth
                    .set(self.template_depth.get().saturating_sub(1));
            }
            return Continue;
        }
        match name {
            "template" => self.template_depth.set(self.template_depth.get() + 1),
            "script" => return RawData(RawKind::ScriptData),
            "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                return RawData(RawKind::Rawtext);
            }
            "title" | "textarea" => return RawData(RawKind::Rcdata),
            "plaintext" => return TokenSinkResult::Plaintext,
            "img" if self.template_depth.get() == 0 => {
                let src = tag
                    .attrs
                    .iter()
                    .find(|attr| &*attr.name.local == "src");
                self.result.replace(Some(match src {
                    Some(attr) => decode_image(attr.value.as_ref()),
                    None => Ok(None),
                }));
            }
            _ => {}
        }
        Continue
    }
}

pub fn extract_image(mut html: &str) -> Result<Option<ClipboardImage>> {
    if !html.contains('<') {
        return Ok(None);
    }
    let tokenizer = Tokenizer::new(FirstImage::default(), Default::default());
    let queue = BufferQueue::default();
    let mut pending = 0;
    while !html.is_empty() {
        let boundary = html.floor_char_boundary(CHUNK.min(html.len()));
        let (chunk, rest) = html.split_at(boundary);
        html = rest;
        queue.push_back(chunk.into());
        let _ = tokenizer.feed(&queue);
        if let Some(result) = tokenizer.sink.result.take() {
            return result;
        }
        pending = if tokenizer.sink.progressed.replace(false) {
            chunk.len()
        } else {
            pending + chunk.len()
        };
        ensure!(
            pending <= MAX_TOKEN_INPUT,
            "Clipboard HTML tag exceeds the image parser limit"
        );
    }
    tokenizer.end();
    tokenizer.sink.result.take().unwrap_or(Ok(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn picks_the_first_image_element_and_decodes_html_entities() {
        let html = r#"<!-- <img src='ignored'> --><script>"<img src='ignored'>"</script>
          <style>/* <img> */</style><textarea><img></textarea>
          <template><template><img></template></template>
          <P title='quoted > <img>'><IMG SRC=' data:image&#x2f;PNG;charset=utf-8;base64,iVBO&#10;Rw0K Ggo= '>
          <img src='data:image/gif;base64,R0lGODlh'>"#;
        let found = extract_image(html).unwrap().unwrap();
        assert_eq!((found.mime, found.extension), ("image/png", "png"));
        assert_eq!(found.bytes, b"\x89PNG\r\n\x1a\n");
        for first in [
            "<img>",
            "<img src='file:///unopened'>",
            "<img src='https://example.invalid/image'>",
        ] {
            assert!(extract_image(&format!("{first}{html}")).unwrap().is_none());
        }
        assert!(extract_image("<p>no image</p>").unwrap().is_none());
        assert!(extract_image("<img src='🖼:,'>").unwrap().is_none());
    }

    #[test]
    fn accepts_supported_formats_without_reencoding_the_image() {
        let pixel = image::DynamicImage::ImageRgb8(image::RgbImage::new(1, 1));
        for (format, name, mime, extension) in [
            (ImageFormat::Png, "PNG", "image/png", "png"),
            (ImageFormat::Jpeg, "jpg", "image/jpeg", "jpg"),
            (ImageFormat::Gif, "gif", "image/gif", "gif"),
            (ImageFormat::WebP, "webp", "image/webp", "webp"),
            (ImageFormat::Bmp, "bmp", "image/bmp", "bmp"),
        ] {
            let mut encoded = Cursor::new(Vec::new());
            pixel.write_to(&mut encoded, format).unwrap();
            let bytes = encoded.into_inner();
            let payload = BASE64.encode(&bytes);
            let html = format!(
                "<img src=\"data:image/{name};base64,{}\">",
                payload.trim_end_matches('=')
            );
            let result = extract_image(&html).unwrap().unwrap();
            assert_eq!((result.mime, result.extension), (mime, extension));
            assert_eq!(result.bytes, bytes);
        }
    }

    #[test]
    fn rejects_unsupported_mismatched_and_malformed_data() {
        for uri in [
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/png;base64,R0lGODlh",
            "data:image/png;base64,A",
            "data:image/png;base64,AAAA==",
            "data:image/png;base64,AA=ÿ",
            "data:image/png;base64,iVBO!w0KGgo=",
            "data:image/png;base64,iVBO Rw0KGgo=Z",
        ] {
            assert!(
                extract_image(&format!("<img src='{uri}'>")).is_err(),
                "{uri}"
            );
        }
        for src in [
            "data:text/plain;base64,dGV4dA==",
            "data:image/png,other",
            "data:image/png;base64,  ",
        ] {
            assert!(
                extract_image(&format!("<img src='{src}'>"))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(!meaningful_plain("\u{200b}\n\u{a0}\t\u{feff}"));
        assert!(meaningful_plain("贴图说明"));
    }

    #[test]
    fn bounds_decoded_size_at_the_padded_base64_boundary() {
        for size in [MAX_IMAGE_BYTES, MAX_IMAGE_BYTES + 1] {
            let mut bytes = vec![0; size];
            bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
            let mut html = String::from("<img src='data:image/png;base64,");
            BASE64.encode_string(&bytes, &mut html);
            html.push_str("'>");
            let result = extract_image(&html);
            if size == MAX_IMAGE_BYTES {
                let parsed = result.unwrap().unwrap();
                assert_eq!(parsed.bytes, bytes);
                assert_eq!(parsed.bytes.capacity(), MAX_IMAGE_BYTES);
            } else {
                assert!(result.unwrap_err().to_string().contains("8 MiB"));
            }
        }
    }
}
