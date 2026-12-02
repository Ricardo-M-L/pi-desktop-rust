//! QR pairing uses the luminance plane directly. The small color preview is independent of decoding.
use crate::PairOffer;
use anyhow::{Result, ensure};
use eframe::egui::{Color32, ColorImage};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod camera;
#[cfg(target_os = "android")]
pub(crate) use android::{Outcome, Scan};

pub(super) struct Plane<'a> {
    pub data: &'a [u8],
    pub row: usize,
    pub step: usize,
}

impl Plane<'_> {
    fn covers(&self, width: usize, height: usize) -> bool {
        if width == 0 || height == 0 || self.step == 0 {
            return false;
        }
        let Some(last_x) = (width - 1).checked_mul(self.step) else {
            return false;
        };
        self.row > last_x
            && (height - 1)
                .checked_mul(self.row)
                .and_then(|n| n.checked_add(last_x))
                .is_some_and(|n| n < self.data.len())
    }
    fn at(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.row + x * self.step]
    }
}

// A handheld camera often holds a steady image while waiting for a QR.
// Compare distributed luminance samples before converting or uploading another texture.
#[cfg(any(target_os = "android", test))]
struct Scene([u8; 32 * 24]);
impl Scene {
    fn sample(w: usize, h: usize, y: &Plane<'_>) -> Result<Self> {
        ensure!(y.covers(w, h), "Incomplete luminance plane");
        let mut samples = [0; 32 * 24];
        for (index, value) in samples.iter_mut().enumerate() {
            let x = (2 * (index % 32) + 1) * w / 64;
            let row = (2 * (index / 32) + 1) * h / 48;
            *value = y.at(x, row);
        }
        Ok(Self(samples))
    }
    fn differs(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .filter(|(a, b)| a.abs_diff(**b) >= 8)
            .take(4)
            .count()
            == 4
    }
}

#[derive(Default)]
struct Decoder {
    qr: quircs::Quirc,
    compact: Vec<u8>,
}

enum Code {
    Pair(PairOffer),
    Invalid,
}

impl Decoder {
    fn read(&mut self, w: usize, h: usize, plane: &Plane<'_>) -> Result<Option<Code>> {
        ensure!(
            w <= 4096 && h <= 4096 && w * h <= 2_100_000 && plane.covers(w, h),
            "Invalid camera image"
        );
        let y: &[u8] = if plane.row == w && plane.step == 1 {
            &plane.data[..w * h]
        } else {
            self.compact.clear();
            for row in 0..h {
                if plane.step == 1 {
                    self.compact
                        .extend_from_slice(&plane.data[row * plane.row..row * plane.row + w]);
                } else {
                    self.compact.extend((0..w).map(|x| plane.at(x, row)));
                }
            }
            &self.compact
        };
        let mut invalid = false;
        for code in self.qr.identify(w, h, y).flatten() {
            if let Ok(decoded) = code.decode() {
                if let Ok(text) = std::str::from_utf8(&decoded.payload)
                    && let Ok(offer) = PairOffer::decode(text)
                {
                    return Ok(Some(Code::Pair(offer)));
                }
                invalid = true;
            }
        }
        Ok(invalid.then_some(Code::Invalid))
    }
}

fn preview(w: usize, h: usize, y: &Plane<'_>, u: &Plane<'_>, v: &Plane<'_>) -> Result<ColorImage> {
    ensure!(
        w.max(h) <= 4096
            && y.covers(w, h)
            && u.covers(w.div_ceil(2), h.div_ceil(2))
            && v.covers(w.div_ceil(2), h.div_ceil(2)),
        "Camera preview planes are incomplete"
    );
    let sample = w.max(h).div_ceil(480).max(1);
    let size = [w.div_ceil(sample), h.div_ceil(sample)];
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    let byte = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
    for row in (0..h).step_by(sample) {
        for x in (0..w).step_by(sample) {
            let luma = 298 * (i32::from(y.at(x, row)) - 16).max(0);
            let cb = i32::from(u.at(x / 2, row / 2)) - 128;
            let cr = i32::from(v.at(x / 2, row / 2)) - 128;
            pixels.push(Color32::from_rgb(
                byte(luma + 409 * cr),
                byte(luma - 100 * cb - 208 * cr),
                byte(luma + 516 * cb),
            ));
        }
    }
    Ok(ColorImage::new(size, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use qrcodegen::{QrCode, QrCodeEcc};

    fn qr_image(text: &str, padding: usize, step: usize) -> (Vec<u8>, usize, usize) {
        let qr = QrCode::encode_text(text, QrCodeEcc::Medium).unwrap();
        let width = (qr.size() as usize + 8) * 4;
        let row = width * step + padding;
        let mut bytes = vec![255; row * width];
        for y in 0..width {
            for x in 0..width {
                if qr.get_module((x / 4) as i32 - 4, (y / 4) as i32 - 4) {
                    bytes[y * row + x * step] = 0;
                }
            }
        }
        (bytes, width, row)
    }
    #[test]
    fn camera_plane_decodes_the_desktop_offer_with_padding() {
        let offer = serde_json::json!({"v":1,"hostId":"qa","hostName":"Studio",
            "hostPub":pi_remote_protocol::encode([7;32]),"pairToken":"fixture-token-abcdefghijkl",
            "endpoints":["ws://127.0.0.1:3210"],"exp":4_102_444_800_000_i64});
        let link = format!(
            "pidesk://pair#{}",
            URL_SAFE_NO_PAD.encode(offer.to_string())
        );
        let mut decoder = Decoder::default();
        for (padding, step) in [(0, 1), (17, 1), (5, 2)] {
            let (data, width, row) = qr_image(&link, padding, step);
            let Some(Code::Pair(value)) = decoder
                .read(
                    width,
                    width,
                    &Plane {
                        data: &data,
                        row,
                        step,
                    },
                )
                .unwrap()
            else {
                panic!("valid QR was missed")
            };
            assert_eq!(value.host.host_name, "Studio");
        }
    }
    #[test]
    fn stationary_preview_ignores_sensor_noise_and_detects_new_content() {
        let snapshot = |v: &[u8]| {
            Scene::sample(
                64,
                48,
                &Plane {
                    data: v,
                    row: 64,
                    step: 1,
                },
            )
            .unwrap()
        };
        let first = snapshot(&[120; 64 * 48]);
        assert!(!first.differs(&snapshot(&[121; 64 * 48])));
        let mut moved = [121; 64 * 48];
        moved[64 * 20..64 * 28].fill(40);
        assert!(first.differs(&snapshot(&moved)));
    }

    #[test]
    fn unrelated_qr_is_distinct_from_an_empty_frame() {
        let (data, width, row) = qr_image("unrelated code", 0, 1);
        let mut decoder = Decoder::default();
        assert!(matches!(
            decoder
                .read(
                    width,
                    width,
                    &Plane {
                        data: &data,
                        row,
                        step: 1
                    }
                )
                .unwrap(),
            Some(Code::Invalid)
        ));
        let blank = vec![128; width * width];
        assert!(
            decoder
                .read(
                    width,
                    width,
                    &Plane {
                        data: &blank,
                        row,
                        step: 1
                    }
                )
                .unwrap()
                .is_none()
        );
        assert!(
            decoder
                .read(
                    width,
                    width,
                    &Plane {
                        data: &blank[..4],
                        row,
                        step: 1
                    }
                )
                .is_err()
        );
    }
    #[test]
    fn preview_reads_padded_chroma_and_limits_texture_size() {
        let y = vec![235; 641 * 3];
        let chroma = vec![128; 642 * 2];
        let color = Plane {
            data: &chroma,
            row: 642,
            step: 2,
        };
        let image = preview(
            641,
            3,
            &Plane {
                data: &y,
                row: 641,
                step: 1,
            },
            &color,
            &color,
        )
        .unwrap();
        assert_eq!(image.size, [321, 2]);
        assert!(image.pixels.iter().all(|&color| color == Color32::WHITE));
        assert!(
            preview(
                641,
                3,
                &Plane {
                    data: &y,
                    row: 641,
                    step: 1
                },
                &Plane {
                    data: &[],
                    row: 1,
                    step: 1
                },
                &color
            )
            .is_err()
        );
    }

    #[test]
    #[ignore = "requires a fresh pairing QR rendered by the native desktop"]
    fn pairs_from_desktop_window_pixels() -> anyhow::Result<()> {
        let image = image::open(std::env::var("PI_QA_PAIRING_SCREEN")?)?.into_luma8();
        let (w, h) = (image.width() as usize, image.height() as usize);
        let code = Decoder::default().read(
            w,
            h,
            &Plane {
                data: &image,
                row: w,
                step: 1,
            },
        )?;
        let Some(Code::Pair(offer)) = code else {
            anyhow::bail!("No pairing QR in rendered pixels")
        };
        let secret = x25519_dalek::StaticSecret::from(pi_remote_protocol::random::<32>()?);
        let mut connection = offer.connect(&secret, "QR acceptance")?;
        anyhow::ensure!(connection.peer.host_id == offer.host.host_id);
        let projects = connection.call("project.list", serde_json::json!({}), |_, _| {})?;
        anyhow::ensure!(projects["projects"].as_array().is_some_and(Vec::is_empty));
        Ok(())
    }
}
