//! `LITEBRISK_IDE_SMOKE_FILEOPEN=1` (on an empty scratch folder): files that are not text. Writes a
//! 40×20 `pic.png` and a `pack.zip` of two files, then checks: the picture opens in an image
//! tab (not the editor) with its size read; the archive opens no tab but offers Extract,
//! Open in System App and Cancel; Extract makes `pack/` with both files and the Project tree
//! shows it. `=image` or `=archive` stays open on that step for `scripts/ui-shot.ps1`.
//! Prints `smoke-fileopen:` lines; exits 1 on a failure.

use crate::workspace::{PopupKind, Tab, Target, Workspace};
use gpui::{AsyncWindowContext, Context, Window};
use std::io::Write as _;
use std::time::Duration;

fn wait(cx: &AsyncWindowContext, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-fileopen: ok {what}");
    } else {
        eprintln!("smoke-fileopen: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

impl Workspace {
    pub(in crate::workspace) fn fileopen_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_FILEOPEN").unwrap_or_default();
        let root = self.root.clone();
        let pic = root.join("pic.png");
        let mut im = image::RgbImage::new(40, 20);
        for (x, _, p) in im.enumerate_pixels_mut() {
            *p = if x < 20 { image::Rgb([200, 60, 60]) } else { image::Rgb([60, 90, 200]) };
        }
        check(im.save(&pic).is_ok(), "pic.png written", &pic);
        let zp = root.join("pack.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).expect("pack.zip"));
            let o = zip::write::SimpleFileOptions::default();
            for (name, body) in [("readme.txt", "hello"), ("src/main.py", "print(1)\n")] {
                let _ = w.start_file(name, o);
                let _ = w.write_all(body.as_bytes());
            }
            let _ = w.finish();
        }
        self.tree.reload(0);
        self.open_file(&pic, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut dims = None;
            for _ in 0..50 {
                wait(cx, 100).await;
                dims = this
                    .update(cx, |t, cx| match t.active.and_then(|i| t.tabs.get(i)) {
                        Some(Tab::Image(v)) => Some(v.read(cx).dims()),
                        _ => None,
                    })
                    .ok()
                    .flatten();
                if dims.is_some_and(|d| d.is_some()) {
                    break;
                }
            }
            check(dims.is_some(), "pic.png opens in an image tab", dims);
            check(dims == Some(Some((40, 20))), "the image tab reads 40 × 20", dims);
            let editors = this.update(cx, |t, _| t.tabs.iter().filter(|x| matches!(x, Tab::Editor(_))).count()).unwrap_or(99);
            check(editors == 0, "no editor tab for the picture", editors);
            if hold == "image" {
                return;
            }

            let tabs_before = this.update(cx, |t, _| t.tabs.len()).unwrap_or(0);
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&zp, window, cx));
            wait(cx, 200).await;
            let offer = this
                .update(cx, |t, _| {
                    let p = t.popup.as_ref()?;
                    matches!(p.kind, PopupKind::Confirm).then(|| p.items.iter().map(|i| (i.label.clone(), i.target.clone())).collect::<Vec<_>>())
                })
                .ok()
                .flatten()
                .unwrap_or_default();
            let labels: Vec<_> = offer.iter().map(|o| o.0.as_str()).collect();
            check(labels == ["Extract to “pack”", "Open in System App", "Cancel"], "the archive offers Extract", &labels);
            let tabs_after = this.update(cx, |t, _| t.tabs.len()).unwrap_or(0);
            check(tabs_after == tabs_before, "no tab for the archive", (tabs_before, tabs_after));
            if hold == "archive" {
                return;
            }
            let Some((_, Target::Extract(a, d))) = offer.into_iter().next() else {
                return check(false, "an Extract row", "none");
            };
            let _ = this.update(cx, |t, cx| t.extract_archive(a, d, cx));
            let dir = root.join("pack");
            let mut shown = false;
            for _ in 0..50 {
                wait(cx, 100).await;
                shown = this.update(cx, |t, _| t.tree.find(&dir).is_some()).unwrap_or(false);
                if shown && dir.join("src").join("main.py").exists() {
                    break;
                }
            }
            check(std::fs::read_to_string(dir.join("readme.txt")).ok().as_deref() == Some("hello"), "pack/readme.txt extracted", dir.join("readme.txt"));
            check(dir.join("src").join("main.py").exists(), "pack/src/main.py extracted", ());
            check(shown, "the Project tree shows pack/", shown);
            // A second Extract goes to a new folder, never over the first.
            check(crate::file_open::extract_dir(&zp) == root.join("pack (2)"), "a second Extract goes to “pack (2)”", crate::file_open::extract_dir(&zp));
            eprintln!("smoke-fileopen: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
