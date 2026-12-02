use super::*;
use eframe::egui::{pos2, vec2};
use image::Rgba;

const PAPER: Rgba<u8> = Rgba([213, 235, 216, 255]);
const BLUE: Rgba<u8> = Rgba([140, 195, 222, 255]);
const RED: Rgba<u8> = Rgba([239, 68, 68, 255]);

fn page() -> Page {
    Page {
        title: "海岸".into(),
        url: "https://example.org/notes".into(),
    }
}

#[test]
fn retina_crops_keep_thirty_two_points_of_context_and_clip_to_the_page() {
    let image = RgbaImage::from_pixel(512, 256, PAPER);
    let logical = vec2(256., 128.);
    let rect = Rect::from_two_pos(pos2(0.75, 0.75), pos2(0.25, 0.25));
    let cropped = render::crop(
        &image,
        logical,
        &Target::Area(rect),
        true,
        std::iter::empty(),
    )
    .unwrap();
    assert_eq!(cropped.dimensions(), (384, 256));
    assert_eq!(*cropped.get_pixel(63, 110), RED);
    assert_eq!(*cropped.get_pixel(12, 110), PAPER);
    let edge = Target::Area(Rect::from_min_max(pos2(-0.1, -0.2), pos2(0.125, 0.25)));
    let clipped = render::crop(&image, logical, &edge, false, std::iter::empty()).unwrap();
    assert_eq!(clipped.dimensions(), (128, 128));
    assert!(clipped.pixels().all(|p| *p == PAPER));
}

#[test]
fn sheet_preserves_each_frame_and_writes_scaled_labels_for_long_unicode_comments() {
    let area = Rect::from_min_max(pos2(0.125, 0.25), pos2(0.625, 0.75));
    let mut items = vec![];
    for (frame, w, h, color, text) in [(1, 80, 30, PAPER, "植物 <&>"), (2, 2000, 80, BLUE, "水面")]
    {
        items.push(render::Item {
            target: Target::Area(area),
            comment: text.into(),
            frame,
            crop: RgbaImage::from_pixel(w, h, color),
        });
    }
    let export = Export::new(&page(), items, vec2(256., 128.), Lang::Zh);
    assert!(export.text.contains("1. 区域 128×64 @ (32, 32): 植物 <&>"));
    assert!(export.text.contains("2. 区域 128×64 @ (32, 32): 水面"));
    let image = export.image().unwrap();
    assert_eq!(image.dimensions(), (1000, 142));
    assert_eq!(*image.get_pixel(20, 40), PAPER);
    assert_eq!(*image.get_pixel(900, 120), BLUE);
    assert_eq!(*image.get_pixel(500, 65), Rgba([255; 4]));
    assert_eq!(*image.get_pixel(1, 5), RED);
    assert_eq!(*image.get_pixel(1, 79), RED);
}

#[test]
fn stale_frames_and_scroll_acknowledgments_cannot_cancel_a_newer_session() {
    let ctx = egui::Context::default();
    let mut browser = Browser::default();
    browser.open("about:blank", false).unwrap();
    let view = browser.selected().unwrap().view_id();
    browser.annotation = Some(Session {
        view,
        ticket: Ticket {
            session: 8,
            frame: 3,
        },
        page: page(),
        logical: vec2(300., 200.),
        editor: None,
        inspection: 18,
        capture_after: None,
    });
    browser.receive_annotation(Reply::Frame(7, 3, Err("old session".into())), &ctx);
    browser.receive_annotation(Reply::Frame(8, 2, Err("old scroll".into())), &ctx);
    browser.receive_annotation(Reply::Scrolled(8, 2), &ctx);
    assert!(browser.annotation.as_ref().unwrap().capture_after.is_none());
    assert!(browser.error.is_empty());
    browser.annotation_navigation(view);
    browser.receive_annotation(Reply::Frame(8, 3, Ok(RgbaImage::new(4, 4))), &ctx);
    assert!(!browser.annotation_open());
}
