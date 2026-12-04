//! BRISK_SMOKE_SETTINGSZIP=1 with `APPDATA` in an empty temporary folder: Export Settings
//! (the parts offered, the zip written), then the settings changed and the keymap deleted,
//! then Import Settings of that zip (the parts listed, applied, the restart note). Exits with 1
//! on a failure. `=export` / `=import` stay open with that dialog (for ui-shot).
//!
//! BRISK_SMOKE_ZEN=1: Distraction Free Mode and Zen Mode entered and left through their
//! actions, with the Project and Run windows open before; prints what is hidden and where the
//! editor's text starts. Exits with 1 on a failure. `=df` / `=zen` stay open in that mode.

use crate::workspace::{zen_ui::Mode, BottomTool, LeftTool, Workspace};
use gpui::{Context, Window};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn settings_zip_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("BRISK_SMOKE_SETTINGSZIP").unwrap_or_default();
        let cfg = brisk_db::config_dir();
        let zip = std::env::temp_dir().join(format!("brisk-settings-smoke-{}.zip", std::process::id()));
        let mut failed = false;
        let mut check = |ok: bool, what: String| {
            eprintln!("smoke-settingszip: {} {what}", if ok { "ok" } else { "FAIL" });
            failed |= !ok;
        };
        // Settings to carry: a light theme, a keymap change, a file template, a dictionary.
        let mut s = brisk_settings::current();
        s.light = true;
        s.font_size = 15.0;
        brisk_settings::apply(&s);
        check(brisk_settings::save(&s).is_ok(), format!("settings saved in {}", cfg.display()));
        let _ = std::fs::write(cfg.join("keymap.json"), "{\n  \"bindings\": []\n}\n");
        let _ = std::fs::create_dir_all(cfg.join("fileTemplates"));
        let _ = std::fs::write(cfg.join("fileTemplates").join("Python Script.py"), "# ${NAME}\n");
        let _ = std::fs::write(cfg.join("dictionary.txt"), "brisk\n");
        self.dispatch(brisk_keymap::Action::ExportSettings, window, cx);
        let offered: Vec<&str> = self.transfer.as_ref().map(|t| t.part_ids()).unwrap_or_default();
        check(offered == ["settings", "keymap", "file-templates", "dictionary"], format!("export offers {offered:?}"));
        if which == "export" {
            return;
        }
        self.export_settings_to(&offered, &zip, cx);
        check(
            zip.is_file() && self.transfer.is_none(),
            format!("exported to {} ({} bytes)", zip.display(), std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0)),
        );
        // Change everything, then import.
        s.light = false;
        s.font_size = 12.0;
        brisk_settings::apply(&s);
        let _ = brisk_settings::save(&s);
        let _ = std::fs::remove_file(cfg.join("keymap.json"));
        let _ = std::fs::remove_dir_all(cfg.join("fileTemplates"));
        self.import_settings_from(&zip, cx);
        let listed: Vec<&str> = self.transfer.as_ref().map(|t| t.part_ids()).unwrap_or_default();
        check(listed == offered, format!("import lists {listed:?}"));
        if which == "import" {
            return;
        }
        self.transfer_import(window, cx);
        let now = brisk_settings::current();
        check(now.light && (now.font_size - 15.0).abs() < 0.01, format!("settings back: light={} font {}", now.light, now.font_size));
        check(cfg.join("keymap.json").is_file() && cfg.join("fileTemplates").join("Python Script.py").is_file(), "keymap and file template back".into());
        check(cfg.join("settings.json.bak").is_file(), "the replaced settings.json kept as settings.json.bak".into());
        let done = self.transfer.as_ref().and_then(|t| t.done_message()).unwrap_or_default();
        check(done.0.contains("after a restart") && done.1, format!("result {done:?}"));
        let _ = std::fs::remove_file(&zip);
        eprintln!("smoke-settingszip: {}", if failed { "FAILED" } else { "passed" });
        cx.quit();
        if failed {
            std::process::exit(1);
        }
    }

    pub(in crate::workspace) fn zen_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("BRISK_SMOKE_ZEN").unwrap_or_default();
        let file = self.root.join("zen.py");
        if !file.exists() {
            let body: String = (0..60).map(|i| format!("def f{i}(x):\n    return x + {i}\n\n\n")).collect();
            let _ = std::fs::write(&file, body);
        }
        self.open_file(&file, window, cx);
        self.left = Some(LeftTool::Project);
        self.bottom = Some(BottomTool::Problems);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-zen: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            pause(600).await;
            let text_left = async |this: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncWindowContext| {
                pause(300).await;
                this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).text_area_for_smoke()).unwrap_or_default()).unwrap_or_default()
            };
            let normal = text_left(&this, cx).await;
            eprintln!("smoke-zen: normal: text area {normal:?}");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ToggleDistractionFreeMode, window, cx));
            let df = text_left(&this, cx).await;
            let s = this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default();
            check(s == "mode=Some(DistractionFree) left=false bottom=false stripes_hidden=true bars_hidden=false", format!("distraction free: {s}"));
            // Centered: the margins on both sides of the right-margin-wide text are about equal.
            let centered = |a: (f32, f32, f32)| a.0 > 40.0 && (a.0 - (a.2 - a.0 - a.1)).abs() < 40.0;
            check(centered(df), format!("distraction free: text area {df:?} (left, text width, editor width)"));
            if which == "df" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ToggleZenMode, window, cx));
            let zen = text_left(&this, cx).await;
            let s = this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default();
            check(s == "mode=Some(Zen) left=false bottom=false stripes_hidden=true bars_hidden=true", format!("zen: {s}"));
            check(centered(zen), format!("zen: text area {zen:?}"));
            if which == "zen" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ToggleZenMode, window, cx));
            let back = text_left(&this, cx).await;
            let s = this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default();
            check(s == "mode=None left=true bottom=true stripes_hidden=false bars_hidden=false", format!("left zen: {s}"));
            check((back.0 - normal.0).abs() < 1.0, format!("left zen: text area {back:?}"));
            let label = this.update(cx, |t, _| t.zen_label(Mode::DistractionFree)).unwrap_or_default();
            check(label == "Enter Distraction Free Mode", format!("menu label {label:?}"));
            eprintln!("smoke-zen: {}", if failed { "FAILED" } else { "passed" });
            let _ = this.update(cx, |_, cx| cx.quit());
            if failed {
                std::process::exit(1);
            }
        })
        .detach();
    }
}
