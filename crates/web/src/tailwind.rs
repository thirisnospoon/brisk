//! Tailwind CSS without Node: whether a project uses it, its theme (Tailwind's defaults, the
//! project's installed `tailwindcss` package when there is one, and the project's own
//! `@theme` blocks or `tailwind.config.js`), the utility classes that theme makes, and the CSS
//! of any class, with variants (`md:hover:`), negative values, arbitrary values (`p-[3px]`)
//! and opacity modifiers (`bg-sky-500/50`).
//!
//! The theme is kept as Tailwind 4 writes it, `--namespace-name: value` (`--color-red-500`,
//! `--spacing`, `--text-xl`, `--radius-md`, `--breakpoint-md`); a Tailwind 3 config is read
//! into the same names.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How a project uses Tailwind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    /// 3 or 4.
    pub version: u8,
    /// `tailwind.config.{js,cjs,mjs,ts}`.
    pub config: Option<PathBuf>,
    /// Stylesheets with `@import "tailwindcss"` or `@tailwind` (where `@theme` blocks are).
    pub stylesheets: Vec<PathBuf>,
    /// The installed package (`node_modules/tailwindcss`).
    pub package: Option<PathBuf>,
}

const CONFIGS: [&str; 4] = ["tailwind.config.js", "tailwind.config.cjs", "tailwind.config.mjs", "tailwind.config.ts"];

/// Tailwind in a project whose files (relative, with `/`) are `files`: a config file, a
/// stylesheet that imports it, or the package in `package.json`. None when it does not use it.
pub fn detect(root: &Path, files: &[String]) -> Option<Setup> {
    let mut s = Setup::default();
    for f in files {
        let name = f.rsplit('/').next().unwrap_or(f);
        if CONFIGS.contains(&name) && !f.contains("node_modules/") {
            // The one nearest the root.
            if s.config.as_ref().is_none_or(|c| c.components().count() > root.join(f).components().count()) {
                s.config = Some(root.join(f));
            }
        }
        if matches!(f.rsplit('.').next(), Some("css" | "pcss" | "postcss" | "scss")) && !f.contains("node_modules/") {
            let p = root.join(f);
            if std::fs::metadata(&p).is_ok_and(|m| m.len() < 1 << 20) {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    if imports_tailwind(&t) {
                        s.stylesheets.push(p);
                    }
                }
            }
        }
    }
    let pkg = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
    let declared = pkg.contains("\"tailwindcss\"") || pkg.contains("\"@tailwindcss/");
    if s.config.is_none() && s.stylesheets.is_empty() && !declared {
        return None;
    }
    let installed = root.join("node_modules/tailwindcss");
    let installed_version = std::fs::read_to_string(installed.join("package.json"))
        .ok()
        .and_then(|t| t.split("\"version\"").nth(1).and_then(|r| r.split('"').nth(1)).and_then(|v| v.split('.').next()?.parse().ok()));
    if installed.is_dir() {
        s.package = Some(installed);
    }
    let v4_css =
        s.stylesheets.iter().any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@import \"tailwindcss") || t.contains("@import 'tailwindcss")));
    s.version = installed_version.unwrap_or(if v4_css || s.config.is_none() { 4 } else { 3 });
    Some(s)
}

/// A stylesheet that brings Tailwind in.
pub fn imports_tailwind(css: &str) -> bool {
    css.contains("@import \"tailwindcss") || css.contains("@import 'tailwindcss") || css.contains("@tailwind ")
}

/// A theme: `name` (without `--`) → value, in the order they were read (later wins).
#[derive(Clone, Debug, Default)]
pub struct Theme {
    pub version: u8,
    vars: Vec<(String, String)>,
}

impl Theme {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn set(&mut self, name: &str, value: &str) {
        // `--color-*: initial` drops the namespace's defaults.
        if let Some(ns) = name.strip_suffix("-*").filter(|_| value.trim() == "initial") {
            self.vars.retain(|(k, _)| !(k == ns || k.starts_with(&format!("{ns}-"))));
            return;
        }
        if name == "*" && value.trim() == "initial" {
            self.vars.clear();
            return;
        }
        self.vars.push((name.to_string(), value.trim().to_string()));
    }

    /// The names under `ns-` (`color` → `red-500`, `brand`, …), each once, with their values.
    pub fn namespace(&self, ns: &str) -> Vec<(String, String)> {
        let pre = format!("{ns}-");
        let mut out: Vec<(String, String)> = Vec::new();
        for (k, v) in &self.vars {
            let Some(name) = k.strip_prefix(&pre) else { continue };
            // `--text-xl--line-height` belongs to `text-xl`.
            if name.contains("--") {
                continue;
            }
            match out.iter_mut().find(|(n, _)| n == name) {
                Some(e) => e.1 = v.clone(),
                None => out.push((name.to_string(), v.clone())),
            }
        }
        out
    }

    /// The project's theme: Tailwind's defaults (from the installed package when there is
    /// one), then its config file and its stylesheets' `@theme` blocks.
    pub fn load(setup: &Setup) -> Theme {
        let mut t = Theme { version: setup.version, vars: Vec::new() };
        let installed = setup.package.as_ref().and_then(|p| std::fs::read_to_string(p.join("theme.css")).ok());
        match installed {
            Some(css) => t.read_css(&css),
            None => t.defaults(),
        }
        if setup.version == 3 {
            if let Some(colors) = setup.package.as_ref().and_then(|p| std::fs::read_to_string(p.join("lib/public/colors.js")).ok()) {
                for (k, v) in flatten(&Js::Object(parse_js_object(&colors).unwrap_or_default()), "") {
                    t.set(&format!("color-{k}"), &v);
                }
            }
        }
        if let Some(cfg) = setup.config.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
            t.read_config(&cfg);
        }
        for p in &setup.stylesheets {
            if let Ok(css) = std::fs::read_to_string(p) {
                t.read_css(&css);
            }
        }
        t
    }

    /// The custom properties of `@theme` blocks in a stylesheet.
    pub fn read_css(&mut self, css: &str) {
        let mut from = 0;
        while let Some(i) = css[from..].find("@theme") {
            let at = from + i;
            let Some(open) = css[at..].find('{').map(|o| at + o) else { break };
            let mut depth = 0;
            let mut end = css.len();
            for (j, c) in css[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + j;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let body = strip_comments(&css[open + 1..end]);
            for decl in body.split(';') {
                let decl = decl.trim();
                if let Some((k, v)) = decl.strip_prefix("--").and_then(|d| d.split_once(':')) {
                    self.set(k.trim(), v);
                }
            }
            from = end;
        }
    }

    /// A Tailwind 3 config: `theme` replaces a namespace, `theme.extend` adds to it.
    pub fn read_config(&mut self, js: &str) {
        // `theme:` (not `defaultTheme` or a `theme` in a comment).
        let Some(start) = js
            .match_indices("theme")
            .map(|(i, _)| i)
            .find(|&i| js[i + 5..].trim_start().starts_with(':') && !js[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.'))
        else {
            return;
        };
        let Some(obj) = parse_js_object(&js[start..]) else { return };
        let ns = |key: &str| -> Option<&'static str> {
            Some(match key {
                "colors" | "backgroundColor" | "textColor" => "color",
                "spacing" => "spacing",
                "fontSize" => "text",
                "borderRadius" => "radius",
                "screens" => "breakpoint",
                "fontFamily" => "font",
                "fontWeight" => "font-weight",
                "boxShadow" => "shadow",
                "maxWidth" => "container",
                "letterSpacing" => "tracking",
                "lineHeight" => "leading",
                _ => return None,
            })
        };
        for (key, val) in &obj {
            if key == "extend" {
                if let Js::Object(ext) = val {
                    for (k, v) in ext {
                        if let Some(n) = ns(k) {
                            self.config_values(n, v);
                        }
                    }
                }
            } else if let Some(n) = ns(key) {
                // Without `extend` the project's values replace Tailwind's.
                self.set(&format!("{n}-*"), "initial");
                self.config_values(n, val);
            }
        }
    }

    fn config_values(&mut self, ns: &str, v: &Js) {
        for (k, val) in flatten(v, "") {
            if ns == "spacing" && k.is_empty() {
                continue;
            }
            self.set(&format!("{ns}-{k}"), &val);
        }
        // fontSize: ['1.5rem', { lineHeight: '2rem' }] / ['1.5rem', '2rem'].
        if let (Js::Object(m), "text") = (v, ns) {
            for (k, val) in m {
                if let Js::Array(a) = val {
                    match a.get(1) {
                        Some(Js::Str(lh)) => self.set(&format!("text-{k}--line-height"), lh),
                        Some(Js::Object(o)) => {
                            if let Some((_, Js::Str(lh))) = o.iter().find(|(k, _)| k == "lineHeight") {
                                self.set(&format!("text-{k}--line-height"), lh);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Tailwind's defaults, for a project without the package installed.
    fn defaults(&mut self) {
        for (name, shades) in PALETTE {
            for (i, hex) in shades.split(' ').enumerate() {
                let shade = if i == 0 {
                    50
                } else if i == 10 {
                    950
                } else {
                    i * 100
                };
                self.set(&format!("color-{name}-{shade}"), hex);
            }
        }
        self.set("color-black", "#000");
        self.set("color-white", "#fff");
        self.set("spacing", "0.25rem");
        let v4 = self.version >= 4;
        let bp: [(&str, &str); 5] = if v4 {
            [("sm", "40rem"), ("md", "48rem"), ("lg", "64rem"), ("xl", "80rem"), ("2xl", "96rem")]
        } else {
            [("sm", "640px"), ("md", "768px"), ("lg", "1024px"), ("xl", "1280px"), ("2xl", "1536px")]
        };
        for (k, v) in bp {
            self.set(&format!("breakpoint-{k}"), v);
        }
        for (k, size, lh) in [
            ("xs", "0.75rem", "1rem"),
            ("sm", "0.875rem", "1.25rem"),
            ("base", "1rem", "1.5rem"),
            ("lg", "1.125rem", "1.75rem"),
            ("xl", "1.25rem", "1.75rem"),
            ("2xl", "1.5rem", "2rem"),
            ("3xl", "1.875rem", "2.25rem"),
            ("4xl", "2.25rem", "2.5rem"),
            ("5xl", "3rem", "1"),
            ("6xl", "3.75rem", "1"),
            ("7xl", "4.5rem", "1"),
            ("8xl", "6rem", "1"),
            ("9xl", "8rem", "1"),
        ] {
            self.set(&format!("text-{k}"), size);
            self.set(&format!("text-{k}--line-height"), lh);
        }
        for (k, v) in [
            ("thin", "100"),
            ("extralight", "200"),
            ("light", "300"),
            ("normal", "400"),
            ("medium", "500"),
            ("semibold", "600"),
            ("bold", "700"),
            ("extrabold", "800"),
            ("black", "900"),
        ] {
            self.set(&format!("font-weight-{k}"), v);
        }
        self.set("font-sans", "ui-sans-serif, system-ui, sans-serif, \"Apple Color Emoji\", \"Segoe UI Emoji\"");
        self.set("font-serif", "ui-serif, Georgia, Cambria, \"Times New Roman\", Times, serif");
        self.set("font-mono", "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace");
        let radius: &[(&str, &str)] = if v4 {
            &[
                ("xs", "0.125rem"),
                ("sm", "0.25rem"),
                ("md", "0.375rem"),
                ("lg", "0.5rem"),
                ("xl", "0.75rem"),
                ("2xl", "1rem"),
                ("3xl", "1.5rem"),
                ("4xl", "2rem"),
            ]
        } else {
            &[("sm", "0.125rem"), ("DEFAULT", "0.25rem"), ("md", "0.375rem"), ("lg", "0.5rem"), ("xl", "0.75rem"), ("2xl", "1rem"), ("3xl", "1.5rem")]
        };
        for (k, v) in radius {
            self.set(&format!("radius-{k}"), v);
        }
        for (k, v) in [
            ("2xs", "0 1px rgb(0 0 0 / 0.05)"),
            ("xs", "0 1px 2px 0 rgb(0 0 0 / 0.05)"),
            ("sm", "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)"),
            ("md", "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)"),
            ("lg", "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)"),
            ("xl", "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)"),
            ("2xl", "0 25px 50px -12px rgb(0 0 0 / 0.25)"),
        ] {
            self.set(&format!("shadow-{k}"), v);
        }
        for (k, v) in [
            ("3xs", "16rem"),
            ("2xs", "18rem"),
            ("xs", "20rem"),
            ("sm", "24rem"),
            ("md", "28rem"),
            ("lg", "32rem"),
            ("xl", "36rem"),
            ("2xl", "42rem"),
            ("3xl", "48rem"),
            ("4xl", "56rem"),
            ("5xl", "64rem"),
            ("6xl", "72rem"),
            ("7xl", "80rem"),
        ] {
            self.set(&format!("container-{k}"), v);
        }
        for (k, v) in [("tighter", "-0.05em"), ("tight", "-0.025em"), ("normal", "0em"), ("wide", "0.025em"), ("wider", "0.05em"), ("widest", "0.1em")] {
            self.set(&format!("tracking-{k}"), v);
        }
        for (k, v) in [("none", "1"), ("tight", "1.25"), ("snug", "1.375"), ("normal", "1.5"), ("relaxed", "1.625"), ("loose", "2")] {
            self.set(&format!("leading-{k}"), v);
        }
        for (k, v) in [("xs", "4px"), ("sm", "8px"), ("md", "12px"), ("lg", "16px"), ("xl", "24px"), ("2xl", "40px"), ("3xl", "64px")] {
            self.set(&format!("blur-{k}"), v);
        }
    }

    /// The spacing unit (`--spacing`) as a number and its unit: (0.25, "rem").
    fn spacing_unit(&self) -> (f64, String) {
        let v = self.get("spacing").unwrap_or("0.25rem");
        let n: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        (n.parse().unwrap_or(0.25), v[n.len()..].to_string())
    }

    /// A spacing value by its name: `4` → `1rem`, `px` → `1px`, `1/2` → `50%`, a name of
    /// the theme's own (`--spacing-18`), or a multiple of the unit.
    fn spacing(&self, name: &str) -> Option<String> {
        if let Some(v) = self.get(&format!("spacing-{name}")) {
            return Some(v.to_string());
        }
        if name == "px" {
            return Some("1px".into());
        }
        if let Some((a, b)) = name.split_once('/') {
            let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
            return (b != 0.).then(|| format!("{}%", trim_num(a / b * 100.)));
        }
        let n: f64 = name.parse().ok()?;
        if n < 0. || (n * 4.).fract() != 0. {
            return None;
        }
        let (unit, u) = self.spacing_unit();
        Some(if n == 0. { "0px".into() } else { format!("{}{u}", trim_num(n * unit)) })
    }
}

fn trim_num(x: f64) -> String {
    let s = format!("{x:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn strip_comments(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].split_once("*/").map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    out
}

// ---- A small reader of JS object literals (config files, colors.js) ----------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Js {
    Str(String),
    Object(Vec<(String, Js)>),
    Array(Vec<Js>),
    Other,
}

/// The first object literal in `text`: `{ key: 'value', nested: { … }, list: [ … ] }` with
/// comments; what is not a string, object or array (functions, spreads, calls) is `Other`.
pub fn parse_js_object(text: &str) -> Option<Vec<(String, Js)>> {
    let b = text.as_bytes();
    let mut i = text.find('{')?;
    match value(b, &mut i) {
        Js::Object(o) => Some(o),
        _ => None,
    }
}

fn skip_ws(b: &[u8], i: &mut usize) {
    loop {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
        if b[*i..].starts_with(b"//") {
            while *i < b.len() && b[*i] != b'\n' {
                *i += 1;
            }
        } else if b[*i..].starts_with(b"/*") {
            *i += 2;
            while *i + 1 < b.len() && !b[*i..].starts_with(b"*/") {
                *i += 1;
            }
            *i += 2;
        } else {
            return;
        }
    }
}

fn string(b: &[u8], i: &mut usize) -> String {
    let q = b[*i];
    *i += 1;
    let mut out = Vec::new();
    while *i < b.len() && b[*i] != q {
        if b[*i] == b'\\' && *i + 1 < b.len() {
            *i += 1;
        }
        out.push(b[*i]);
        *i += 1;
    }
    *i += 1;
    String::from_utf8_lossy(&out).into_owned()
}

fn value(b: &[u8], i: &mut usize) -> Js {
    skip_ws(b, i);
    if *i >= b.len() {
        return Js::Other;
    }
    match b[*i] {
        b'{' => {
            *i += 1;
            let mut o = Vec::new();
            loop {
                skip_ws(b, i);
                if *i >= b.len() {
                    break;
                }
                match b[*i] {
                    b'}' => {
                        *i += 1;
                        break;
                    }
                    b',' => *i += 1,
                    b'.' => {
                        // `...spread`
                        skip_expr(b, i);
                    }
                    q @ (b'"' | b'\'' | b'`') => {
                        let _ = q;
                        let k = string(b, i);
                        entry(b, i, k, &mut o);
                    }
                    b'[' => {
                        // a computed key
                        skip_expr(b, i);
                    }
                    _ => {
                        let s = *i;
                        while *i < b.len() && (b[*i].is_ascii_alphanumeric() || matches!(b[*i], b'_' | b'$' | b'.')) {
                            *i += 1;
                        }
                        if *i == s {
                            *i += 1;
                            continue;
                        }
                        let k = String::from_utf8_lossy(&b[s..*i]).into_owned();
                        entry(b, i, k, &mut o);
                    }
                }
            }
            Js::Object(o)
        }
        b'[' => {
            *i += 1;
            let mut a = Vec::new();
            loop {
                skip_ws(b, i);
                if *i >= b.len() {
                    break;
                }
                match b[*i] {
                    b']' => {
                        *i += 1;
                        break;
                    }
                    b',' => *i += 1,
                    _ => a.push(value(b, i)),
                }
            }
            Js::Array(a)
        }
        b'"' | b'\'' | b'`' => Js::Str(string(b, i)),
        _ => {
            let s = *i;
            skip_expr(b, i);
            let raw = String::from_utf8_lossy(&b[s..*i]).trim().to_string();
            // A number is as good as a string (`500: '#…'` keys, `lineHeight: 1`).
            if !raw.is_empty() && raw.parse::<f64>().is_ok() {
                Js::Str(raw)
            } else {
                Js::Other
            }
        }
    }
}

fn entry(b: &[u8], i: &mut usize, key: String, o: &mut Vec<(String, Js)>) {
    skip_ws(b, i);
    if b.get(*i) == Some(&b':') {
        *i += 1;
        let v = value(b, i);
        o.push((key, v));
    } else if b.get(*i) == Some(&b'(') {
        // a method: `fn() { … }`
        skip_expr(b, i);
    }
}

/// Past an expression, up to the `,` / `}` / `]` that ends it at this depth.
fn skip_expr(b: &[u8], i: &mut usize) {
    let mut depth = 0i32;
    while *i < b.len() {
        match b[*i] {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => {
                if depth == 0 {
                    return;
                }
                depth -= 1;
            }
            b',' if depth == 0 => return,
            b'"' | b'\'' | b'`' => {
                string(b, i);
                continue;
            }
            _ => {}
        }
        *i += 1;
    }
}

/// Nested objects of strings as `a-b` names (`DEFAULT` names the parent itself).
fn flatten(v: &Js, prefix: &str) -> Vec<(String, String)> {
    let join = |k: &str| match (prefix, k) {
        ("", k) => k.to_string(),
        (p, "DEFAULT") => p.to_string(),
        (p, k) => format!("{p}-{k}"),
    };
    let mut out = Vec::new();
    match v {
        Js::Object(m) => {
            for (k, v) in m {
                match v {
                    Js::Str(s) => out.push((join(k), s.clone())),
                    Js::Object(_) => out.extend(flatten(v, &join(k))),
                    Js::Array(a) => {
                        if let Some(Js::Str(s)) = a.first() {
                            out.push((join(k), s.clone()));
                        }
                    }
                    Js::Other => {}
                }
            }
        }
        Js::Array(a) => {
            if let Some(Js::Str(s)) = a.first() {
                out.push((prefix.to_string(), s.clone()));
            }
        }
        _ => {}
    }
    out
}

// ---- Utilities -----------------------------------------------------------------------------

/// A utility class and the declarations it makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Utility {
    pub class: String,
    pub css: String,
    /// The color it sets, for a swatch.
    pub color: Option<String>,
}

const SPACING_KEYS: &str = "0 px 0.5 1 1.5 2 2.5 3 3.5 4 5 6 7 8 9 10 11 12 14 16 20 24 28 32 36 40 44 48 52 56 60 64 72 80 96";
const FRACTIONS: &str = "1/2 1/3 2/3 1/4 2/4 3/4 1/5 2/5 3/5 4/5 1/6 5/6 full";

/// Utilities whose value is a spacing: (prefix, properties, negative allowed).
const SPACED: &[(&str, &[&str], bool)] = &[
    ("p", &["padding"], false),
    ("px", &["padding-left", "padding-right"], false),
    ("py", &["padding-top", "padding-bottom"], false),
    ("pt", &["padding-top"], false),
    ("pr", &["padding-right"], false),
    ("pb", &["padding-bottom"], false),
    ("pl", &["padding-left"], false),
    ("ps", &["padding-inline-start"], false),
    ("pe", &["padding-inline-end"], false),
    ("m", &["margin"], true),
    ("mx", &["margin-left", "margin-right"], true),
    ("my", &["margin-top", "margin-bottom"], true),
    ("mt", &["margin-top"], true),
    ("mr", &["margin-right"], true),
    ("mb", &["margin-bottom"], true),
    ("ml", &["margin-left"], true),
    ("ms", &["margin-inline-start"], true),
    ("me", &["margin-inline-end"], true),
    ("gap", &["gap"], false),
    ("gap-x", &["column-gap"], false),
    ("gap-y", &["row-gap"], false),
    ("space-x", &["margin-left"], true),
    ("space-y", &["margin-top"], true),
    ("inset", &["inset"], true),
    ("inset-x", &["left", "right"], true),
    ("inset-y", &["top", "bottom"], true),
    ("top", &["top"], true),
    ("right", &["right"], true),
    ("bottom", &["bottom"], true),
    ("left", &["left"], true),
    ("w", &["width"], false),
    ("h", &["height"], false),
    ("size", &["width", "height"], false),
    ("min-w", &["min-width"], false),
    ("min-h", &["min-height"], false),
    ("max-h", &["max-height"], false),
    ("basis", &["flex-basis"], false),
    ("indent", &["text-indent"], true),
    ("scroll-m", &["scroll-margin"], true),
    ("scroll-p", &["scroll-padding"], false),
    ("translate-x", &["--tw-translate-x"], true),
    ("translate-y", &["--tw-translate-y"], true),
];

/// Utilities whose value is a color: (prefix, property).
const COLORED: &[(&str, &str)] = &[
    ("bg", "background-color"),
    ("text", "color"),
    ("border", "border-color"),
    ("border-t", "border-top-color"),
    ("border-b", "border-bottom-color"),
    ("ring", "--tw-ring-color"),
    ("ring-offset", "--tw-ring-offset-color"),
    ("outline", "outline-color"),
    ("divide", "border-color"),
    ("decoration", "text-decoration-color"),
    ("placeholder", "color"),
    ("accent", "accent-color"),
    ("caret", "caret-color"),
    ("fill", "fill"),
    ("stroke", "stroke"),
    ("shadow", "--tw-shadow-color"),
    ("from", "--tw-gradient-from"),
    ("via", "--tw-gradient-via"),
    ("to", "--tw-gradient-to"),
];

/// Utilities that take no value from the theme.
const FIXED: &str = "\
block|display: block
inline-block|display: inline-block
inline|display: inline
flex|display: flex
inline-flex|display: inline-flex
grid|display: grid
inline-grid|display: inline-grid
contents|display: contents
table|display: table
hidden|display: none
static|position: static
fixed|position: fixed
absolute|position: absolute
relative|position: relative
sticky|position: sticky
flex-row|flex-direction: row
flex-row-reverse|flex-direction: row-reverse
flex-col|flex-direction: column
flex-col-reverse|flex-direction: column-reverse
flex-wrap|flex-wrap: wrap
flex-nowrap|flex-wrap: nowrap
flex-1|flex: 1 1 0%
flex-auto|flex: 1 1 auto
flex-initial|flex: 0 1 auto
flex-none|flex: none
grow|flex-grow: 1
grow-0|flex-grow: 0
shrink|flex-shrink: 1
shrink-0|flex-shrink: 0
items-start|align-items: flex-start
items-end|align-items: flex-end
items-center|align-items: center
items-baseline|align-items: baseline
items-stretch|align-items: stretch
justify-start|justify-content: flex-start
justify-end|justify-content: flex-end
justify-center|justify-content: center
justify-between|justify-content: space-between
justify-around|justify-content: space-around
justify-evenly|justify-content: space-evenly
justify-items-center|justify-items: center
content-center|align-content: center
content-between|align-content: space-between
self-auto|align-self: auto
self-start|align-self: flex-start
self-end|align-self: flex-end
self-center|align-self: center
self-stretch|align-self: stretch
place-items-center|place-items: center
place-content-center|place-content: center
overflow-auto|overflow: auto
overflow-hidden|overflow: hidden
overflow-visible|overflow: visible
overflow-scroll|overflow: scroll
overflow-x-auto|overflow-x: auto
overflow-y-auto|overflow-y: auto
overflow-x-hidden|overflow-x: hidden
overflow-y-hidden|overflow-y: hidden
truncate|overflow: hidden; text-overflow: ellipsis; white-space: nowrap
text-left|text-align: left
text-center|text-align: center
text-right|text-align: right
text-justify|text-align: justify
text-start|text-align: start
text-end|text-align: end
italic|font-style: italic
not-italic|font-style: normal
underline|text-decoration-line: underline
line-through|text-decoration-line: line-through
no-underline|text-decoration-line: none
uppercase|text-transform: uppercase
lowercase|text-transform: lowercase
capitalize|text-transform: capitalize
normal-case|text-transform: none
whitespace-normal|white-space: normal
whitespace-nowrap|white-space: nowrap
whitespace-pre|white-space: pre
whitespace-pre-wrap|white-space: pre-wrap
whitespace-pre-line|white-space: pre-line
break-words|overflow-wrap: break-word
break-all|word-break: break-all
text-ellipsis|text-overflow: ellipsis
antialiased|-webkit-font-smoothing: antialiased; -moz-osx-font-smoothing: grayscale
list-none|list-style-type: none
list-disc|list-style-type: disc
list-decimal|list-style-type: decimal
cursor-pointer|cursor: pointer
cursor-default|cursor: default
cursor-not-allowed|cursor: not-allowed
cursor-wait|cursor: wait
cursor-text|cursor: text
cursor-move|cursor: move
pointer-events-none|pointer-events: none
pointer-events-auto|pointer-events: auto
select-none|user-select: none
select-text|user-select: text
select-all|user-select: all
resize|resize: both
resize-none|resize: none
visible|visibility: visible
invisible|visibility: hidden
collapse|visibility: collapse
sr-only|position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border-width: 0
not-sr-only|position: static; width: auto; height: auto; padding: 0; margin: 0; overflow: visible; clip: auto; white-space: normal
border|border-width: 1px
border-0|border-width: 0px
border-2|border-width: 2px
border-4|border-width: 4px
border-8|border-width: 8px
border-t|border-top-width: 1px
border-r|border-right-width: 1px
border-b|border-bottom-width: 1px
border-l|border-left-width: 1px
border-x|border-left-width: 1px; border-right-width: 1px
border-y|border-top-width: 1px; border-bottom-width: 1px
border-solid|border-style: solid
border-dashed|border-style: dashed
border-dotted|border-style: dotted
border-none|border-style: none
rounded-none|border-radius: 0
rounded-full|border-radius: calc(infinity * 1px)
ring|box-shadow: 0 0 0 1px var(--tw-ring-color)
ring-0|box-shadow: 0 0 0 0px var(--tw-ring-color)
ring-1|box-shadow: 0 0 0 1px var(--tw-ring-color)
ring-2|box-shadow: 0 0 0 2px var(--tw-ring-color)
ring-4|box-shadow: 0 0 0 4px var(--tw-ring-color)
outline-none|outline: 2px solid transparent; outline-offset: 2px
outline|outline-style: solid
shadow-none|box-shadow: 0 0 #0000
shadow-inner|box-shadow: inset 0 2px 4px 0 rgb(0 0 0 / 0.05)
transition|transition-property: color, background-color, border-color, text-decoration-color, fill, stroke, opacity, box-shadow, transform, filter, backdrop-filter; transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); transition-duration: 150ms
transition-all|transition-property: all; transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); transition-duration: 150ms
transition-colors|transition-property: color, background-color, border-color, text-decoration-color, fill, stroke; transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); transition-duration: 150ms
transition-opacity|transition-property: opacity; transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); transition-duration: 150ms
transition-transform|transition-property: transform, translate, scale, rotate; transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); transition-duration: 150ms
transition-none|transition-property: none
ease-linear|transition-timing-function: linear
ease-in|transition-timing-function: cubic-bezier(0.4, 0, 1, 1)
ease-out|transition-timing-function: cubic-bezier(0, 0, 0.2, 1)
ease-in-out|transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1)
animate-spin|animation: spin 1s linear infinite
animate-ping|animation: ping 1s cubic-bezier(0, 0, 0.2, 1) infinite
animate-pulse|animation: pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite
animate-bounce|animation: bounce 1s infinite
animate-none|animation: none
object-contain|object-fit: contain
object-cover|object-fit: cover
object-fill|object-fit: fill
object-center|object-position: center
aspect-auto|aspect-ratio: auto
aspect-square|aspect-ratio: 1 / 1
aspect-video|aspect-ratio: 16 / 9
container|width: 100%
mx-auto|margin-left: auto; margin-right: auto
my-auto|margin-top: auto; margin-bottom: auto
m-auto|margin: auto
ml-auto|margin-left: auto
mr-auto|margin-right: auto
mt-auto|margin-top: auto
mb-auto|margin-bottom: auto
w-auto|width: auto
w-screen|width: 100vw
w-min|width: min-content
w-max|width: max-content
w-fit|width: fit-content
h-auto|height: auto
h-screen|height: 100vh
h-dvh|height: 100dvh
h-svh|height: 100svh
h-min|height: min-content
h-max|height: max-content
h-fit|height: fit-content
min-h-screen|min-height: 100vh
min-h-dvh|min-height: 100dvh
max-w-none|max-width: none
max-w-full|max-width: 100%
max-w-prose|max-width: 65ch
max-w-screen|max-width: 100vw
size-auto|width: auto; height: auto
inset-0|inset: 0px
top-auto|top: auto
grid-flow-row|grid-auto-flow: row
grid-flow-col|grid-auto-flow: column
grid-flow-dense|grid-auto-flow: dense
col-auto|grid-column: auto
col-span-full|grid-column: 1 / -1
row-span-full|grid-row: 1 / -1
grid-cols-none|grid-template-columns: none
grid-cols-subgrid|grid-template-columns: subgrid
z-auto|z-index: auto
order-first|order: -9999
order-last|order: 9999
float-left|float: left
float-right|float: right
float-none|float: none
clear-both|clear: both
isolate|isolation: isolate
box-border|box-sizing: border-box
box-content|box-sizing: content-box
appearance-none|appearance: none
bg-fixed|background-attachment: fixed
bg-cover|background-size: cover
bg-contain|background-size: contain
bg-center|background-position: center
bg-no-repeat|background-repeat: no-repeat
bg-gradient-to-r|background-image: linear-gradient(to right, var(--tw-gradient-stops))
bg-gradient-to-b|background-image: linear-gradient(to bottom, var(--tw-gradient-stops))
bg-gradient-to-br|background-image: linear-gradient(to bottom right, var(--tw-gradient-stops))
bg-linear-to-r|background-image: linear-gradient(to right, var(--tw-gradient-stops))
bg-linear-to-b|background-image: linear-gradient(to bottom, var(--tw-gradient-stops))
bg-none|background-image: none
blur|filter: blur(8px)
blur-none|filter: none
grayscale|filter: grayscale(100%)
invert|filter: invert(100%)
backdrop-blur|backdrop-filter: blur(8px)
will-change-transform|will-change: transform
scroll-smooth|scroll-behavior: smooth
snap-x|scroll-snap-type: x var(--tw-scroll-snap-strictness)
snap-start|scroll-snap-align: start
snap-center|scroll-snap-align: center
align-middle|vertical-align: middle
align-top|vertical-align: top
align-bottom|vertical-align: bottom";

/// The default palette (Tailwind 3's colours; Tailwind 4 writes the same ones in oklch):
/// shades 50, 100 … 900, 950.
const PALETTE: &[(&str, &str)] = &[
    ("slate", "#f8fafc #f1f5f9 #e2e8f0 #cbd5e1 #94a3b8 #64748b #475569 #334155 #1e293b #0f172a #020617"),
    ("gray", "#f9fafb #f3f4f6 #e5e7eb #d1d5db #9ca3af #6b7280 #4b5563 #374151 #1f2937 #111827 #030712"),
    ("zinc", "#fafafa #f4f4f5 #e4e4e7 #d4d4d8 #a1a1aa #71717a #52525b #3f3f46 #27272a #18181b #09090b"),
    ("neutral", "#fafafa #f5f5f5 #e5e5e5 #d4d4d4 #a3a3a3 #737373 #525252 #404040 #262626 #171717 #0a0a0a"),
    ("stone", "#fafaf9 #f5f5f4 #e7e5e4 #d6d3d1 #a8a29e #78716c #57534e #44403c #292524 #1c1917 #0c0a09"),
    ("red", "#fef2f2 #fee2e2 #fecaca #fca5a5 #f87171 #ef4444 #dc2626 #b91c1c #991b1b #7f1d1d #450a0a"),
    ("orange", "#fff7ed #ffedd5 #fed7aa #fdba74 #fb923c #f97316 #ea580c #c2410c #9a3412 #7c2d12 #431407"),
    ("amber", "#fffbeb #fef3c7 #fde68a #fcd34d #fbbf24 #f59e0b #d97706 #b45309 #92400e #78350f #451a03"),
    ("yellow", "#fefce8 #fef9c3 #fef08a #fde047 #facc15 #eab308 #ca8a04 #a16207 #854d0e #713f12 #422006"),
    ("lime", "#f7fee7 #ecfccb #d9f99d #bef264 #a3e635 #84cc16 #65a30d #4d7c0f #3f6212 #365314 #1a2e05"),
    ("green", "#f0fdf4 #dcfce7 #bbf7d0 #86efac #4ade80 #22c55e #16a34a #15803d #166534 #14532d #052e16"),
    ("emerald", "#ecfdf5 #d1fae5 #a7f3d0 #6ee7b7 #34d399 #10b981 #059669 #047857 #065f46 #064e3b #022c22"),
    ("teal", "#f0fdfa #ccfbf1 #99f6e4 #5eead4 #2dd4bf #14b8a6 #0d9488 #0f766e #115e59 #134e4a #042f2e"),
    ("cyan", "#ecfeff #cffafe #a5f3fc #67e8f9 #22d3ee #06b6d4 #0891b2 #0e7490 #155e75 #164e63 #083344"),
    ("sky", "#f0f9ff #e0f2fe #bae6fd #7dd3fc #38bdf8 #0ea5e9 #0284c7 #0369a1 #075985 #0c4a6e #082f49"),
    ("blue", "#eff6ff #dbeafe #bfdbfe #93c5fd #60a5fa #3b82f6 #2563eb #1d4ed8 #1e40af #1e3a8a #172554"),
    ("indigo", "#eef2ff #e0e7ff #c7d2fe #a5b4fc #818cf8 #6366f1 #4f46e5 #4338ca #3730a3 #312e81 #1e1b4b"),
    ("violet", "#f5f3ff #ede9fe #ddd6fe #c4b5fd #a78bfa #8b5cf6 #7c3aed #6d28d9 #5b21b6 #4c1d95 #2e1065"),
    ("purple", "#faf5ff #f3e8ff #e9d5ff #d8b4fe #c084fc #a855f7 #9333ea #7e22ce #6b21a8 #581c87 #3b0764"),
    ("fuchsia", "#fdf4ff #fae8ff #f5d0fe #f0abfc #e879f9 #d946ef #c026d3 #a21caf #86198f #701a75 #4a044e"),
    ("pink", "#fdf2f8 #fce7f3 #fbcfe8 #f9a8d4 #f472b6 #ec4899 #db2777 #be185d #9d174d #831843 #500724"),
    ("rose", "#fff1f2 #ffe4e6 #fecdd3 #fda4af #fb7185 #f43f5e #e11d48 #be123c #9f1239 #881337 #4c0519"),
];

/// Variants offered in completion, with what they mean.
const VARIANTS: &[(&str, &str)] = &[
    ("hover", "&:hover"),
    ("focus", "&:focus"),
    ("focus-visible", "&:focus-visible"),
    ("focus-within", "&:focus-within"),
    ("active", "&:active"),
    ("disabled", "&:disabled"),
    ("visited", "&:visited"),
    ("checked", "&:checked"),
    ("required", "&:required"),
    ("invalid", "&:invalid"),
    ("first", "&:first-child"),
    ("last", "&:last-child"),
    ("odd", "&:nth-child(odd)"),
    ("even", "&:nth-child(even)"),
    ("empty", "&:empty"),
    ("group-hover", ".group:hover &"),
    ("group-focus", ".group:focus &"),
    ("peer-checked", ".peer:checked ~ &"),
    ("peer-focus", ".peer:focus ~ &"),
    ("placeholder", "&::placeholder"),
    ("before", "&::before"),
    ("after", "&::after"),
    ("file", "&::file-selector-button"),
    ("marker", "&::marker"),
    ("selection", "&::selection"),
    ("first-letter", "&::first-letter"),
    ("dark", "@media (prefers-color-scheme: dark)"),
    ("motion-reduce", "@media (prefers-reduced-motion: reduce)"),
    ("print", "@media print"),
    ("rtl", "&:where(:dir(rtl), [dir=\"rtl\"], [dir=\"rtl\"] *)"),
    ("open", "&:is([open], :popover-open)"),
];

/// Every utility of `theme` with its CSS, for completion.
pub fn utilities(theme: &Theme) -> Vec<Utility> {
    let mut out: Vec<Utility> = Vec::new();
    let mut push = |class: String, css: String, color: Option<String>| out.push(Utility { class, css, color });
    for line in FIXED.lines() {
        if let Some((c, css)) = line.split_once('|') {
            push(c.to_string(), css.to_string(), None);
        }
    }
    let mut spacing: Vec<String> = SPACING_KEYS.split(' ').map(str::to_string).collect();
    for (k, _) in theme.namespace("spacing") {
        if !spacing.contains(&k) {
            spacing.push(k);
        }
    }
    for (prefix, props, neg) in SPACED {
        let sized = matches!(*prefix, "w" | "h" | "size" | "basis" | "inset" | "top" | "right" | "bottom" | "left" | "translate-x" | "translate-y");
        let keys = spacing.iter().map(String::as_str).chain(if sized { FRACTIONS.split(' ').collect::<Vec<_>>() } else { Vec::new() });
        for k in keys {
            let Some(v) = (if k == "full" { Some("100%".to_string()) } else { theme.spacing(k) }) else { continue };
            push(format!("{prefix}-{k}"), decls(props, &v), None);
            if *neg && k != "0" && k != "full" {
                push(format!("-{prefix}-{k}"), decls(props, &format!("-{v}")), None);
            }
        }
    }
    let mut colors =
        vec![("inherit".to_string(), "inherit".to_string()), ("current".into(), "currentColor".into()), ("transparent".into(), "transparent".into())];
    colors.extend(theme.namespace("color"));
    for (prefix, prop) in COLORED {
        for (name, v) in &colors {
            push(format!("{prefix}-{name}"), format!("{prop}: {v}"), Some(v.clone()));
        }
    }
    for (k, size) in theme.namespace("text") {
        let lh = theme.get(&format!("text-{k}--line-height"));
        push(
            format!("text-{k}"),
            match lh {
                Some(lh) => format!("font-size: {size}; line-height: {lh}"),
                None => format!("font-size: {size}"),
            },
            None,
        );
    }
    for (k, v) in theme.namespace("font-weight") {
        push(format!("font-{k}"), format!("font-weight: {v}"), None);
    }
    for (k, v) in theme.namespace("font") {
        if k.starts_with("weight") {
            continue;
        }
        push(format!("font-{k}"), format!("font-family: {v}"), None);
    }
    for (k, v) in theme.namespace("radius") {
        let base = if k == "DEFAULT" { String::new() } else { format!("-{k}") };
        push(format!("rounded{base}"), format!("border-radius: {v}"), None);
        for (side, props) in [
            ("t", &["border-top-left-radius", "border-top-right-radius"][..]),
            ("b", &["border-bottom-left-radius", "border-bottom-right-radius"][..]),
            ("l", &["border-top-left-radius", "border-bottom-left-radius"][..]),
            ("r", &["border-top-right-radius", "border-bottom-right-radius"][..]),
        ] {
            push(format!("rounded-{side}{base}"), decls(props, v.as_str()), None);
        }
    }
    if theme.get("radius-DEFAULT").is_none() && theme.version >= 4 {
        push("rounded".into(), "border-radius: 0.25rem".into(), None);
    }
    for (k, v) in theme.namespace("shadow") {
        let name = if k == "DEFAULT" { "shadow".to_string() } else { format!("shadow-{k}") };
        push(name, format!("box-shadow: {v}"), None);
    }
    for (k, v) in theme.namespace("container") {
        push(format!("max-w-{k}"), format!("max-width: {v}"), None);
    }
    for (k, v) in theme.namespace("tracking") {
        push(format!("tracking-{k}"), format!("letter-spacing: {v}"), None);
    }
    for (k, v) in theme.namespace("leading") {
        push(format!("leading-{k}"), format!("line-height: {v}"), None);
    }
    for (k, v) in theme.namespace("blur") {
        push(format!("blur-{k}"), format!("filter: blur({v})"), None);
    }
    for n in 1..=12 {
        push(format!("grid-cols-{n}"), format!("grid-template-columns: repeat({n}, minmax(0, 1fr))"), None);
        push(format!("col-span-{n}"), format!("grid-column: span {n} / span {n}"), None);
        push(format!("order-{n}"), format!("order: {n}"), None);
    }
    for n in 1..=6 {
        push(format!("grid-rows-{n}"), format!("grid-template-rows: repeat({n}, minmax(0, 1fr))"), None);
        push(format!("row-span-{n}"), format!("grid-row: span {n} / span {n}"), None);
        push(format!("line-clamp-{n}"), format!("overflow: hidden; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: {n}"), None);
    }
    for n in [0, 10, 20, 30, 40, 50] {
        push(format!("z-{n}"), format!("z-index: {n}"), None);
    }
    for n in (0..=100).step_by(5) {
        push(format!("opacity-{n}"), format!("opacity: {}", trim_num(n as f64 / 100.)), None);
    }
    for n in [75, 100, 150, 200, 300, 500, 700, 1000] {
        push(format!("duration-{n}"), format!("transition-duration: {n}ms"), None);
        push(format!("delay-{n}"), format!("transition-delay: {n}ms"), None);
    }
    for n in [0, 50, 75, 90, 95, 100, 105, 110, 125, 150] {
        push(format!("scale-{n}"), format!("scale: {n}%"), None);
    }
    for n in [0, 1, 2, 3, 6, 12, 45, 90, 180] {
        push(format!("rotate-{n}"), format!("rotate: {n}deg"), None);
    }
    for n in [0, 1, 2, 4, 8] {
        push(format!("ring-offset-{n}"), format!("--tw-ring-offset-width: {n}px"), None);
        push(format!("outline-{n}"), format!("outline-width: {n}px"), None);
    }
    // A later definition of a class (the project's) wins.
    let mut seen = std::collections::HashSet::new();
    let mut v: Vec<Utility> = out.into_iter().rev().filter(|u| seen.insert(u.class.clone())).collect();
    v.reverse();
    v
}

fn decls(props: &[&str], v: &str) -> String {
    props.iter().map(|p| format!("{p}: {v}")).collect::<Vec<_>>().join("; ")
}

/// Variants for completion: (`hover`, what it means), with the theme's breakpoints.
pub fn variants(theme: &Theme) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = theme.namespace("breakpoint").into_iter().map(|(k, w)| (k, format!("@media (width >= {w})"))).collect();
    v.extend(VARIANTS.iter().map(|(a, b)| (a.to_string(), b.to_string())));
    v
}

/// What the utilities of a theme answer to: built once, asked often.
pub struct Classes {
    pub theme: Theme,
    pub list: Vec<Utility>,
    by_name: HashMap<String, usize>,
}

impl Classes {
    pub fn new(theme: Theme) -> Classes {
        let list = utilities(&theme);
        let by_name = list.iter().enumerate().map(|(i, u)| (u.class.clone(), i)).collect();
        Classes { theme, list, by_name }
    }

    /// The CSS rule of a class as Tailwind would write it, or None when it is not one of
    /// Tailwind's.
    pub fn css(&self, class: &str) -> Option<String> {
        let parts = split_variants(class);
        let (utility, variants) = parts.split_last()?;
        let (important, utility) = match utility.strip_prefix('!').or_else(|| utility.strip_suffix('!')) {
            Some(u) => (true, u),
            None => (false, *utility),
        };
        let mut decl = self.declarations(utility)?;
        if important {
            decl = decl.split("; ").map(|d| format!("{d} !important")).collect::<Vec<_>>().join("; ");
        }
        let mut selector = format!(".{}", escape(class));
        let mut wraps: Vec<String> = Vec::new();
        for v in variants {
            let meaning = self
                .theme
                .get(&format!("breakpoint-{v}"))
                .map(|w| format!("@media (width >= {w})"))
                .or_else(|| VARIANTS.iter().find(|(n, _)| n == v).map(|(_, m)| m.to_string()));
            match meaning {
                Some(m) if m.starts_with('@') => wraps.push(m),
                Some(m) => selector = m.replace('&', &selector),
                // Not a variant Tailwind knows: not one of its classes.
                None => return None,
            }
        }
        let body: String = decl.split("; ").map(|d| format!("  {d};\n")).collect();
        let mut rule = format!("{selector} {{\n{body}}}");
        for w in wraps.iter().rev() {
            let inner: String = rule.lines().map(|l| format!("  {l}\n")).collect();
            rule = format!("{w} {{\n{inner}}}");
        }
        Some(rule)
    }

    /// The declarations of a utility without variants: listed ones, negatives, arbitrary
    /// values (`p-[3px]`, `bg-[#123]`), spacing numbers beyond the list (`p-13`) and opacity
    /// modifiers (`bg-red-500/50`).
    fn declarations(&self, u: &str) -> Option<String> {
        if let Some(&i) = self.by_name.get(u) {
            return Some(self.list[i].css.clone());
        }
        if let Some((base, alpha)) = u.rsplit_once('/').filter(|(_, a)| a.chars().all(|c| c.is_ascii_digit()) && !a.is_empty()) {
            if let Some(&i) = self.by_name.get(base) {
                let it = &self.list[i];
                if let (Some(c), Some((prop, _))) = (&it.color, it.css.split_once(": ")) {
                    return Some(format!("{prop}: color-mix(in oklab, {c} {alpha}%, transparent)"));
                }
            }
        }
        // `p-[3px]`: the family of `p-0` with that value.
        if let Some((prefix, raw)) = u.strip_suffix(']').and_then(|s| s.split_once("-[")) {
            let value = raw.replace('_', " ");
            let (neg, prefix) = match prefix.strip_prefix('-') {
                Some(p) => (true, p),
                None => (false, prefix),
            };
            let value = if neg { format!("calc({value} * -1)") } else { value };
            if let Some((_, props, _)) = SPACED.iter().find(|(p, ..)| *p == prefix) {
                return Some(decls(props, &value));
            }
            if let Some((_, prop)) = COLORED.iter().find(|(p, _)| *p == prefix) {
                // `text-[14px]` is a size, `text-[#333]` a colour.
                if prefix == "text" && value.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    return Some(format!("font-size: {value}"));
                }
                return Some(format!("{prop}: {value}"));
            }
            return match prefix {
                "rounded" => Some(format!("border-radius: {value}")),
                "max-w" => Some(format!("max-width: {value}")),
                "grid-cols" => Some(format!("grid-template-columns: {value}")),
                "z" => Some(format!("z-index: {value}")),
                "shadow" => Some(format!("box-shadow: {value}")),
                _ => None,
            };
        }
        // Tailwind 4 takes any multiple of the spacing unit.
        if self.theme.version >= 4 {
            let (neg, rest) = match u.strip_prefix('-') {
                Some(r) => (true, r),
                None => (false, u),
            };
            let (prefix, key) = rest.rsplit_once('-')?;
            let (_, props, can_neg) = SPACED.iter().find(|(p, ..)| *p == prefix)?;
            let v = self.theme.spacing(key)?;
            if neg && !can_neg {
                return None;
            }
            return Some(decls(props, &if neg { format!("-{v}") } else { v }));
        }
        None
    }
}

/// `md:hover:bg-red-500` → [`md`, `hover`, `bg-red-500`] (not splitting inside `[…]`).
pub fn split_variants(class: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in class.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            ':' if depth == 0 => {
                out.push(&class[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&class[start..]);
    out
}

/// A class name as a CSS selector writes it.
fn escape(class: &str) -> String {
    let mut s = String::new();
    for (i, c) in class.chars().enumerate() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            if i == 0 && c.is_ascii_digit() {
                s.push_str(&format!("\\3{c} "));
            } else {
                s.push(c);
            }
        } else {
            s.push('\\');
            s.push(c);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(version: u8) -> Classes {
        let mut t = Theme { version, vars: Vec::new() };
        t.defaults();
        Classes::new(t)
    }

    #[test]
    fn rules() {
        let c = classes(4);
        assert_eq!(c.css("p-4").unwrap(), ".p-4 {\n  padding: 1rem;\n}");
        assert_eq!(c.css("-mt-2").unwrap(), ".-mt-2 {\n  margin-top: -0.5rem;\n}");
        assert_eq!(c.css("bg-red-500").unwrap(), ".bg-red-500 {\n  background-color: #ef4444;\n}");
        assert_eq!(c.css("w-1/2").unwrap(), ".w-1\\/2 {\n  width: 50%;\n}");
        assert_eq!(c.css("p-13").unwrap(), ".p-13 {\n  padding: 3.25rem;\n}");
        assert_eq!(c.css("p-[3px]").unwrap(), ".p-\\[3px\\] {\n  padding: 3px;\n}");
        assert_eq!(c.css("text-[#333]").unwrap(), ".text-\\[\\#333\\] {\n  color: #333;\n}");
        assert_eq!(c.css("bg-sky-500/50").unwrap(), ".bg-sky-500\\/50 {\n  background-color: color-mix(in oklab, #0ea5e9 50%, transparent);\n}");
        assert_eq!(c.css("text-xl").unwrap(), ".text-xl {\n  font-size: 1.25rem;\n  line-height: 1.75rem;\n}");
        assert_eq!(c.css("md:hover:flex").unwrap(), "@media (width >= 48rem) {\n  .md\\:hover\\:flex:hover {\n    display: flex;\n  }\n}");
        assert!(c.css("card").is_none());
        assert!(c.css("p-1.3").is_none());
        // Tailwind 3 has no arbitrary multiples.
        assert!(classes(3).css("p-13").is_none());
    }

    #[test]
    fn project_themes() {
        let mut t = Theme { version: 4, vars: Vec::new() };
        t.defaults();
        t.read_css("@import \"tailwindcss\";\n@theme {\n  --color-brand: #123456; /* ours */\n  --spacing-18: 4.5rem;\n  --breakpoint-3xl: 120rem;\n}\n");
        let c = Classes::new(t);
        assert_eq!(c.css("text-brand").unwrap(), ".text-brand {\n  color: #123456;\n}");
        assert_eq!(c.css("mt-18").unwrap(), ".mt-18 {\n  margin-top: 4.5rem;\n}");
        assert!(c.css("3xl:block").unwrap().starts_with("@media (width >= 120rem)"));

        let mut t = Theme { version: 3, vars: Vec::new() };
        t.defaults();
        t.read_config(
            "/** @type {import('tailwindcss').Config} */\nmodule.exports = {\n  content: ['./src/**/*.{js,jsx}'],\n  theme: {\n    extend: {\n      colors: { primary: { DEFAULT: '#ff0066', dark: \"#990033\" }, 'accent-2': '#0f0' },\n      fontSize: { huge: ['5rem', { lineHeight: '1' }] },\n    },\n    screens: { tablet: '640px' },\n  },\n  plugins: [require('@tailwindcss/forms')],\n}\n",
        );
        let c = Classes::new(t);
        assert_eq!(c.css("bg-primary").unwrap(), ".bg-primary {\n  background-color: #ff0066;\n}");
        assert_eq!(c.css("border-primary-dark").unwrap(), ".border-primary-dark {\n  border-color: #990033;\n}");
        assert_eq!(c.css("text-accent-2").unwrap(), ".text-accent-2 {\n  color: #0f0;\n}");
        assert_eq!(c.css("text-huge").unwrap(), ".text-huge {\n  font-size: 5rem;\n  line-height: 1;\n}");
        // `screens` without `extend` replaces the breakpoints.
        assert!(c.css("tablet:p-1").is_some_and(|r| r.contains("640px")));
        assert!(c.css("md:p-1").is_none());
        assert!(c.list.len() > 3000, "{}", c.list.len());
    }

    #[test]
    fn detection() {
        let dir = std::env::temp_dir().join(format!("litebrisk-tw-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/index.css"), "@import \"tailwindcss\";\n@theme { --color-x: red; }\n").unwrap();
        let s = detect(&dir, &["src/index.css".into(), "src/App.jsx".into()]).unwrap();
        assert_eq!((s.version, s.stylesheets.len(), s.config.is_none()), (4, 1, true));
        assert!(Theme::load(&s).get("color-x") == Some("red"));
        assert!(detect(&dir, &["src/App.jsx".into()]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
