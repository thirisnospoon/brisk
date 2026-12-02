//! Where an unresolved name can be imported from, as PyCharm's "Import this name": the
//! modules of the project and of the installed packages that define it at their top level,
//! the project's first.

use crate::symbols::SymbolIndex;

/// Where an import comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Project,
    /// An installed package (site-packages).
    Package,
}

/// The module a file of site-packages is imported as: `pkg/sub/mod.py` is `pkg.sub.mod`,
/// `pkg/__init__.pyi` is `pkg`. None for a file that cannot be imported by name (a folder
/// like `foo-1.0` or a name with a dash).
pub fn module_of(rel: &str) -> Option<String> {
    let stem = rel.strip_suffix(".pyi").or_else(|| rel.strip_suffix(".py"))?;
    let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
    let parts: Vec<&str> = stem.split('/').collect();
    let ident = |p: &&str| !p.is_empty() && !p.starts_with(|c: char| c.is_ascii_digit()) && p.chars().all(|c| c == '_' || c.is_alphanumeric());
    (parts.iter().all(ident) && stem != "__init__").then(|| parts.join("."))
}

/// The files of `index` (ids) that define `name` at their top level.
pub fn defining_files(index: &SymbolIndex, name: &str) -> Vec<u32> {
    let mut files: Vec<u32> =
        (0..index.len() as u32).filter(|&i| index.name(i) == name).filter(|&i| index.get(i).container.is_empty()).map(|i| index.get(i).file).collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// The order the candidates are offered in: the project's modules, then the packages'; in
/// each, public modules before those with a `_private` part, modules outside tests before
/// those in them, shallower before deeper, then by name. A package module that is also a
/// project module is offered once, as the project's.
pub fn rank(project: &[String], packages: &[String]) -> Vec<(String, Origin)> {
    let key = |m: &String| {
        let parts: Vec<&str> = m.split('.').collect();
        let private = parts.iter().any(|p| p.starts_with('_'));
        let test = parts.iter().any(|p| matches!(*p, "test" | "tests" | "testing") || p.starts_with("test_"));
        (private, test, parts.len(), m.clone())
    };
    let mut out: Vec<(String, Origin)> = Vec::new();
    for (list, origin) in [(project, Origin::Project), (packages, Origin::Package)] {
        let mut v: Vec<&String> = list.iter().collect();
        v.sort_by_key(|m| key(m));
        v.dedup();
        for m in v {
            if !out.iter().any(|(o, _)| o == m) {
                out.push((m.clone(), origin));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn modules_of_package_files() {
        assert_eq!(module_of("requests/sessions.py").as_deref(), Some("requests.sessions"));
        assert_eq!(module_of("requests/__init__.py").as_deref(), Some("requests"));
        assert_eq!(module_of("six.py").as_deref(), Some("six"));
        assert_eq!(module_of("numpy/core/__init__.pyi").as_deref(), Some("numpy.core"));
        assert_eq!(module_of("foo-1.0/bar.py"), None);
        assert_eq!(module_of("pkg/1bad.py"), None);
        assert_eq!(module_of("__init__.py"), None);
        assert_eq!(module_of("README.txt"), None);
    }

    #[test]
    fn project_first_then_public_shallow_packages() {
        let project = s(&["app.models", "app._compat", "app.tests.factories", "app.api.v1.models"]);
        let packages = s(&["django.db.models", "django.db.models.base", "_pytest.compat", "django.test.utils", "app.models", "attr"]);
        let got: Vec<(String, Origin)> = rank(&project, &packages);
        let names: Vec<&str> = got.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            names,
            [
                "app.models",
                "app.api.v1.models",
                "app.tests.factories",
                "app._compat",
                "attr",
                "django.db.models",
                "django.db.models.base",
                "django.test.utils",
                "_pytest.compat"
            ]
        );
        assert!(got[..4].iter().all(|(_, o)| *o == Origin::Project));
        assert!(got[4..].iter().all(|(_, o)| *o == Origin::Package));
    }

    #[test]
    fn duplicates_once() {
        assert_eq!(rank(&s(&["a.b", "a.b"]), &s(&["c", "c"])), vec![("a.b".to_string(), Origin::Project), ("c".to_string(), Origin::Package)]);
        assert!(rank(&[], &[]).is_empty());
    }
}
