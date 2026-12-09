//! Plots of a run in Litebrisk IDE's Plots tool window, as PyCharm's "Show plots in tool window": a
//! small matplotlib backend (`litebrisk_mpl`, on PYTHONPATH and chosen with MPLBACKEND) whose
//! `plt.show()` saves the open figures as PNG files into a folder Litebrisk IDE reads. Nothing runs
//! when the program does not use matplotlib.

use crate::Command;
use std::path::{Path, PathBuf};

/// The backend module. It writes `<time in ns>-<figure number>.png` (a `.part` file first,
/// so Litebrisk IDE never reads half a picture) and closes the figures, as a window backend's
/// `show()` returns once its windows are closed.
pub const BACKEND: &str = r#""""Litebrisk IDE's matplotlib backend: plt.show() hands the figures to the Plots tool window."""
import os
import time

from matplotlib._pylab_helpers import Gcf
from matplotlib.backend_bases import _Backend
from matplotlib.backends.backend_agg import _BackendAgg


def _save_figures():
    folder = os.environ.get("LITEBRISK_IDE_PLOTS_DIR")
    if not folder:
        return
    os.makedirs(folder, exist_ok=True)
    for manager in Gcf.get_all_fig_managers():
        name = os.path.join(folder, "%d-%d.png" % (time.time_ns(), manager.num))
        try:
            manager.canvas.figure.savefig(name + ".part", format="png")
            os.replace(name + ".part", name)
        except Exception as e:
            print("Litebrisk IDE plots: cannot save figure %s: %s" % (manager.num, e))


@_Backend.export
class _BackendLitebrisk(_BackendAgg):
    @classmethod
    def show(cls, *args, **kwargs):
        _save_figures()
        Gcf.destroy_all()
"#;

fn base() -> PathBuf {
    std::env::temp_dir().join("litebrisk-plots")
}

/// The folder the plots of the project at `root` go to.
pub fn plots_dir(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    root.to_string_lossy().to_lowercase().hash(&mut h);
    base().join(format!("{:016x}", h.finish()))
}

/// The folder that holds `litebrisk_mpl.py`, written when it is missing or old.
fn backend_dir() -> std::io::Result<PathBuf> {
    let dir = base().join("backend");
    let file = dir.join("litebrisk_mpl.py");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(BACKEND) {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&file, BACKEND)?;
    }
    Ok(dir)
}

/// Shows the run's figures in the Plots window, unless its configuration picks a backend
/// (`MPLBACKEND`). The backend's folder goes last on PYTHONPATH.
pub fn apply(cmd: &mut Command, root: &Path) -> std::io::Result<()> {
    if cmd.env.contains_key("MPLBACKEND") {
        return Ok(());
    }
    let dir = backend_dir()?;
    let sep = platform::shell::path_separator();
    let pp = match cmd.env.get("PYTHONPATH").filter(|p| !p.is_empty()) {
        Some(p) => format!("{p}{sep}{}", dir.display()),
        None => dir.display().to_string(),
    };
    cmd.env.insert("PYTHONPATH".into(), pp);
    cmd.env.insert("MPLBACKEND".into(), "module://litebrisk_mpl".into());
    cmd.env.insert("LITEBRISK_IDE_PLOTS_DIR".into(), plots_dir(root).display().to_string());
    Ok(())
}

/// The finished plots in `dir`, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn env_for_the_backend() {
        let root = Path::new("C:/proj");
        let mut cmd = Command { program: "python".into(), args: vec![], cwd: root.into(), env: HashMap::from([("PYTHONPATH".into(), "C:/proj".into())]) };
        apply(&mut cmd, root).unwrap();
        assert_eq!(cmd.env["MPLBACKEND"], "module://litebrisk_mpl");
        assert!(cmd.env["PYTHONPATH"].starts_with("C:/proj"));
        assert!(cmd.env["PYTHONPATH"].ends_with("backend"));
        assert_eq!(cmd.env["LITEBRISK_IDE_PLOTS_DIR"], plots_dir(root).display().to_string());
        assert_eq!(plots_dir(root), plots_dir(Path::new("c:/PROJ")));
        // A configuration that picks a backend keeps it.
        let mut own = Command { env: HashMap::from([("MPLBACKEND".into(), "TkAgg".into())]), ..cmd.clone() };
        apply(&mut own, root).unwrap();
        assert_eq!(own.env["MPLBACKEND"], "TkAgg");
        assert!(!own.env.contains_key("LITEBRISK_IDE_PLOTS_DIR"));
    }
}
