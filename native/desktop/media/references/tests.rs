use super::*;
use crate::{app::Lang, media::Thumbnail, sessions::Transcript};
use base64::{Engine, engine::general_purpose::STANDARD};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::{
    fs,
    io::Cursor,
    path::PathBuf,
    time::{Duration, Instant},
};

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut dst = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(w, h, image::Rgba([5, 16, 27, 255]))
        .write_to(&mut dst, image::ImageFormat::Png)
        .unwrap();
    dst.into_inner()
}

#[test]
fn clipboard_timeline_parses_only_local_image_references_and_keeps_original_prompt() {
    let raw = r#"看 /Users/me/Library/Application Support/pi app/clipboard-images/pi-clipboard-one.png 再看 @"assets/two words.jpg" C:\Users\User Name\AppData\pi\clipboard-images\pi-clipboard-two.GIF @https://invalid/p.png @//server/image.png @\\server\share\a.png https://invalid/tmp/pi-clipboard-url.png @note.txt"#;
    let row = Row::message(&json!({"role":"user","content":raw}));
    assert_eq!(row.text, raw);
    assert_eq!(local_path(r"\\?\C:\Users\me"), Some(r"C:\Users\me"));
    assert!(local_path(r"\\?\UNC\server\share").is_none());
    let names: Vec<_> = row.image_references.iter().map(Reference::name).collect();
    assert_eq!(
        names,
        [
            "pi-clipboard-one.png",
            "two words.jpg",
            "pi-clipboard-two.GIF"
        ]
    );
    assert_eq!(
        &raw[row.image_references[0].span.clone()],
        "/Users/me/Library/Application Support/pi app/clipboard-images/pi-clipboard-one.png"
    );
    assert_eq!(row.image_references[1].path, "assets/two words.jpg");
    assert!(
        Row::message(&json!({"role":"assistant","content":raw}))
            .image_references
            .is_empty()
    );
}

struct Screen {
    gallery: Gallery,
    roots: Vec<PathBuf>,
    rows: Vec<Vec<Row>>,
    desktop: PathBuf,
    selected: usize,
    visible: bool,
}
fn screen(state: Screen) -> Harness<'static, Screen> {
    Harness::new_ui_state(
        |ui, s: &mut Screen| {
            let ctx = ui.ctx().clone();
            s.gallery.poll(&ctx);
            let palette = crate::theme::current(&ctx);
            if !s.visible {
                ui.add_space(10_000.);
            }
            for row in &s.rows[s.selected] {
                s.gallery.user_message(
                    ui,
                    &palette,
                    row,
                    &s.roots[s.selected],
                    &s.desktop,
                    Some(&s.roots[s.selected].join("cli.jsonl")),
                );
            }
            s.gallery
                .finish_frame(&ctx, Lang::En, Some((s.selected, None)));
        },
        state,
    )
}
fn ready(h: &mut Harness<'_, Screen>, count: usize) {
    let until = Instant::now() + Duration::from_secs(5);
    while h.state().gallery.cache.len() < count {
        assert!(Instant::now() < until, "thumbnail worker did not reply");
        std::thread::sleep(Duration::from_millis(4));
        h.step();
    }
    h.step();
}
fn history(root: &Path, messages: &[serde_json::Value]) -> Vec<Row> {
    let mut file = format!("{}\n", json!({"type":"session","id":"cli","cwd":root}));
    for message in messages {
        file.push_str(&format!(
            "{}\n",
            json!({"type":"message","message":message})
        ));
    }
    let path = root.join("cli.jsonl");
    fs::write(&path, file).unwrap();
    Transcript::load(&path, root).unwrap().rows
}

#[test]
fn clipboard_timeline_loads_only_visible_cli_rows_and_caches_across_session_switches() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = dir.path().join("Application Support/pi");
    let clip = desktop.join("clipboard-images");
    let roots = [dir.path().join("A"), dir.path().join("B")];
    for p in [&roots[0], &roots[1], &clip] {
        fs::create_dir_all(p).unwrap();
    }
    let pasted = clip.join("pi-clipboard-pasted.png");
    fs::write(&pasted, png(18, 11)).unwrap();
    fs::write(roots[0].join("art.png"), png(9, 7)).unwrap();
    fs::write(roots[1].join("art.png"), png(12, 6)).unwrap();
    let caption = format!("head {} tail @art.png", pasted.display());
    let rows = vec![
        history(&roots[0], &[json!({"role":"user", "content":caption})]),
        history(
            &roots[1],
            &[json!({"role":"user", "content":[{"type":"text","text":"@art.png @gone.png"}]})],
        ),
    ];
    let mut h = screen(Screen {
        gallery: Default::default(),
        roots: roots.to_vec(),
        rows,
        desktop,
        selected: 0,
        visible: false,
    });
    h.run_steps(3);
    assert!(
        h.state().gallery.worker.is_none(),
        "offscreen images started disk IO"
    );
    h.state_mut().visible = true;
    ready(&mut h, 2);
    h.get_by_label("head");
    h.get_by_label("tail");
    h.get_by_label("pi-clipboard-pasted.png").click();
    h.step();
    assert!(h.state().gallery.is_open());
    assert!(
        h.state()
            .gallery
            .cache
            .iter()
            .any(|c| matches!(&c.image, Thumbnail::Ready(t) if t.size()==[9,7]))
    );
    fs::remove_file(pasted).unwrap();
    h.state_mut().selected = 1;
    ready(&mut h, 4);
    assert!(!h.state().gallery.is_open());
    h.get_by_label("gone.png");
    assert!(
        h.state()
            .gallery
            .cache
            .iter()
            .any(|c| matches!(&c.image, Thumbnail::Ready(t) if t.size()==[12,6]))
    );
    fs::write(roots[1].join("gone.png"), png(3, 4)).unwrap();
    h.run_steps(3);
    assert!(
        h.state()
            .gallery
            .cache
            .iter()
            .any(|c| matches!(c.image, Thumbnail::Error(_)))
    );
    h.state_mut().selected = 0;
    h.run_steps(3);
    h.get_by_label("pi-clipboard-pasted.png").click();
    h.step();
    assert_eq!(
        h.state().gallery.expanded.as_ref().unwrap().size(),
        [18, 11]
    );
    assert_eq!(h.state().gallery.cache.len(), 4);
}

#[test]
fn clipboard_timeline_pairs_native_prompt_bytes_and_preserves_unpaired_cli_images() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("workspace");
    fs::create_dir(&project).unwrap();
    let stale = dir.path().join("clipboard-images/pi-clipboard-pruned.png");
    let image = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png(10,5))});
    let rows = history(
        &project,
        &[
            json!({"role":"user","content":[{"type":"text","text":format!("native {}", stale.display())},image]}),
            json!({"role":"user","content":[{"type":"text","text":"@diagram.png"},image]}),
        ],
    );
    fs::write(project.join("diagram.png"), png(8, 4)).unwrap();
    let mut h = screen(Screen {
        gallery: Default::default(),
        roots: vec![project],
        rows: vec![rows],
        desktop: dir.path().into(),
        selected: 0,
        visible: true,
    });
    ready(&mut h, 3);
    assert_eq!(h.state().gallery.cache.len(), 3);
    assert!(
        h.state()
            .gallery
            .cache
            .iter()
            .all(|c| matches!(c.image, Thumbnail::Ready(_)))
    );
    h.get_by_label("pi-clipboard-pruned.png");
    h.get_by_label("diagram.png");
    h.get_by_label("image/png");
}

#[test]
fn clipboard_timeline_confines_image_reads_and_bounds_encoded_size() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let desktop = dir.path().join("desktop");
    fs::create_dir(&project).unwrap();
    let outside = dir.path().join("outside.png");
    fs::write(&outside, png(1, 1)).unwrap();
    assert!(load(&project, &desktop, &outside).is_err());
    assert!(load(&project, &desktop, Path::new("../outside.png")).is_err());
    assert!(load(&project, &desktop, Path::new("//server/share/file.png")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, project.join("link.png")).unwrap();
        assert!(load(&project, &desktop, Path::new("link.png")).is_err());
    }
    let wide = project.join("wide.png");
    fs::write(&wide, png(2048, 128)).unwrap();
    assert_eq!(load(&project, &desktop, &wide).unwrap().size, [1024, 64]);
    let huge = project.join("huge.png");
    fs::File::create(&huge)
        .unwrap()
        .set_len(files::FULL_LIMIT as u64 + 1)
        .unwrap();
    assert!(load(&project, &desktop, &huge).is_err());
}

#[test]
fn clipboard_timeline_discards_queued_decodes_after_leaving_the_viewport() {
    use crate::media::Worker;
    use std::sync::mpsc;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("workspace");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("art.png"), png(11, 7)).unwrap();
    let (tx, queue) = mpsc::sync_channel(6);
    let (done, rx) = mpsc::sync_channel(2);
    let gallery = Gallery {
        worker: Some(Worker { tx, rx }),
        ..Default::default()
    };
    let mut h = screen(Screen {
        gallery,
        rows: vec![vec![Row::message(
            &json!({"role":"user","content":"@art.png"}),
        )]],
        roots: vec![project],
        desktop: dir.path().into(),
        selected: 0,
        visible: true,
    });
    let queued = queue.try_recv().unwrap();
    h.state_mut().visible = false;
    h.step();
    let key = queued.key;
    assert!(queued.decode().is_none());
    done.send((key, None)).unwrap();
    h.state_mut().visible = true;
    h.step();
    assert_eq!(
        queue.try_recv().unwrap().decode().unwrap().unwrap().size,
        [11, 7]
    );
}

#[cfg(windows)]
#[test]
fn wsl_transcript_can_open_a_mounted_clipboard_image_within_its_original_bound() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    fs::create_dir(&root).unwrap();
    let paste = dir.path().join("clipboard-images");
    fs::create_dir(&paste).unwrap();
    let file = paste.join("pi-clipboard-wsl.png");
    fs::write(&file, png(3, 2)).unwrap();
    let guest = crate::wsl::path::guest("Test", file.to_str().unwrap()).unwrap();
    assert_eq!(
        load(&root, dir.path(), Path::new(&guest)).unwrap().size,
        [3, 2]
    );
    let outside = dir.path().join("outside.png");
    fs::write(&outside, png(3, 2)).unwrap();
    let foreign = crate::wsl::path::guest("Test", outside.to_str().unwrap()).unwrap();
    assert!(load(&root, dir.path(), Path::new(&foreign)).is_err());
}
