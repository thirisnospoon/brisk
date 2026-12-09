//! The `.ipynb` file: nbformat 4 JSON. Litebrisk IDE edits a cell's source, outputs and execution
//! count and adds, removes and moves cells; every other field (metadata, attachments, fields
//! of newer nbformat versions) is kept as it was read. Saving writes what Jupyter writes:
//! keys sorted, one space of indent, text split into lines, a final newline. A notebook
//! saved by Jupyter and not changed is written back byte for byte.

use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    pub fn key(self) -> &'static str {
        match self {
            CellKind::Code => "code",
            CellKind::Markdown => "markdown",
            CellKind::Raw => "raw",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub kind: CellKind,
    pub source: String,
    /// nbformat output objects (`stream`, `display_data`, `execute_result`, `error`). Code
    /// cells only.
    pub outputs: Vec<Value>,
    pub execution_count: Option<u64>,
    /// The cell's other fields (`id`, `metadata`, `attachments`…), kept as read.
    pub rest: Map<String, Value>,
}

impl Cell {
    /// A new cell with an id when the notebook's format has them (4.5 and later).
    pub fn new(kind: CellKind, source: &str, with_id: bool) -> Cell {
        let mut rest = Map::new();
        rest.insert("metadata".into(), Value::Object(Map::new()));
        if with_id {
            rest.insert("id".into(), Value::String(new_id()));
        }
        Cell { kind, source: source.to_string(), outputs: Vec::new(), execution_count: None, rest }
    }

    pub fn id(&self) -> Option<&str> {
        self.rest.get("id").and_then(Value::as_str)
    }

    fn from_json(v: &Value) -> Result<Cell, String> {
        let Some(obj) = v.as_object() else { return Err("a cell is not an object".into()) };
        let kind = match obj.get("cell_type").and_then(Value::as_str) {
            Some("code") => CellKind::Code,
            Some("markdown") => CellKind::Markdown,
            Some("raw") => CellKind::Raw,
            Some(other) => return Err(format!("unknown cell type \"{other}\"")),
            None => return Err("a cell has no cell_type".into()),
        };
        let mut rest = obj.clone();
        rest.remove("cell_type");
        let source = rest.remove("source").map(|s| multiline(&s)).unwrap_or_default();
        let outputs = match rest.remove("outputs") {
            Some(Value::Array(a)) => a,
            _ => Vec::new(),
        };
        let execution_count = rest.remove("execution_count").and_then(|c| c.as_u64());
        Ok(Cell { kind, source, outputs, execution_count, rest })
    }

    fn to_json(&self) -> Value {
        let mut obj = self.rest.clone();
        obj.insert("cell_type".into(), self.kind.key().into());
        obj.insert("source".into(), lines(&self.source));
        if self.kind == CellKind::Code {
            obj.insert("execution_count".into(), self.execution_count.map_or(Value::Null, Value::from));
            obj.insert("outputs".into(), Value::Array(self.outputs.iter().map(normalize_output).collect()));
        }
        Value::Object(obj)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notebook {
    pub cells: Vec<Cell>,
    /// Everything but the cells (`metadata`, `nbformat`, `nbformat_minor`).
    pub rest: Map<String, Value>,
}

impl Default for Notebook {
    /// An empty notebook for Python 3, as Jupyter starts one, with one code cell.
    fn default() -> Self {
        let mut rest = Map::new();
        rest.insert(
            "metadata".into(),
            serde_json::json!({
                "kernelspec": { "display_name": "Python 3", "language": "python", "name": "python3" },
                "language_info": { "name": "python" }
            }),
        );
        rest.insert("nbformat".into(), 4.into());
        rest.insert("nbformat_minor".into(), 5.into());
        Notebook { cells: vec![Cell::new(CellKind::Code, "", true)], rest }
    }
}

impl Notebook {
    /// Reads a notebook. An empty (or blank) file is a new notebook.
    pub fn parse(text: &str) -> Result<Notebook, String> {
        if text.trim().is_empty() {
            return Ok(Notebook::default());
        }
        let v: Value = serde_json::from_str(text).map_err(|e| format!("not a notebook: {e}"))?;
        let Value::Object(mut rest) = v else { return Err("not a notebook: the file is not a JSON object".into()) };
        match rest.get("nbformat").and_then(Value::as_u64) {
            Some(4) => {}
            Some(n) => return Err(format!("nbformat {n} is not supported (only 4)")),
            None => return Err("not a notebook: no nbformat".into()),
        }
        let cells = match rest.remove("cells") {
            Some(Value::Array(a)) => a.iter().map(Cell::from_json).collect::<Result<Vec<_>, _>>()?,
            _ => return Err("not a notebook: no cells".into()),
        };
        Ok(Notebook { cells, rest })
    }

    /// Cells of this notebook need an `id` (nbformat 4.5 and later).
    pub fn has_ids(&self) -> bool {
        self.rest.get("nbformat_minor").and_then(Value::as_u64).is_some_and(|m| m >= 5)
    }

    /// The text written to disk.
    pub fn to_text(&self) -> String {
        let mut obj = self.rest.clone();
        obj.insert("cells".into(), Value::Array(self.cells.iter().map(Cell::to_json).collect()));
        let mut out = String::new();
        write_value(&Value::Object(obj), 0, &mut out);
        out.push('\n');
        out
    }

    /// The kernel's language from the metadata ("python" when not said).
    pub fn language(&self) -> String {
        let meta = self.rest.get("metadata");
        meta.and_then(|m| m.pointer("/kernelspec/language").or_else(|| m.pointer("/language_info/name")))
            .and_then(Value::as_str)
            .unwrap_or("python")
            .to_string()
    }
}

/// A string or a list of strings (nbformat's "multiline string") as one string.
pub fn multiline(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Text as nbformat stores it: a list of lines, each but the last ending in `\n`.
fn lines(s: &str) -> Value {
    Value::Array(s.split_inclusive('\n').map(|l| Value::String(l.to_string())).collect())
}

/// Text fields of an output as line lists, as Jupyter saves them (the kernel sends strings).
fn normalize_output(o: &Value) -> Value {
    let mut o = o.clone();
    let Some(obj) = o.as_object_mut() else { return o };
    if let Some(t) = obj.get_mut("text").filter(|t| t.is_string()) {
        *t = lines(&multiline(t));
    }
    if let Some(Value::Object(data)) = obj.get_mut("data") {
        for (mime, v) in data.iter_mut() {
            if v.is_string() && text_mime(mime) {
                *v = lines(&multiline(v));
            }
        }
    }
    o
}

/// Mime types whose values Jupyter splits into lines (not base64 images, not JSON).
fn text_mime(mime: &str) -> bool {
    mime.starts_with("text/") || mime == "image/svg+xml" || mime == "application/javascript"
}

/// Python's `json.dumps(v, sort_keys=True, indent=1, ensure_ascii=False)`.
fn write_value(v: &Value, depth: usize, out: &mut String) {
    let pad = |out: &mut String, d: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', d));
    };
    match v {
        Value::Object(m) if !m.is_empty() => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(out, depth + 1);
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push_str(": ");
                write_value(&m[*k], depth + 1, out);
            }
            pad(out, depth);
            out.push('}');
        }
        Value::Array(a) if !a.is_empty() => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(out, depth + 1);
                write_value(x, depth + 1, out);
            }
            pad(out, depth);
            out.push(']');
        }
        Value::Object(_) => out.push_str("{}"),
        Value::Array(_) => out.push_str("[]"),
        Value::Number(n) => out.push_str(&python_number(n)),
        other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
    }
}

/// Floats as Python prints them where it differs from Rust (`1e-05`, `1e+20`).
fn python_number(n: &serde_json::Number) -> String {
    let s = n.to_string();
    if !n.is_f64() {
        return s;
    }
    let f = n.as_f64().unwrap_or(0.0);
    let r = format!("{f:?}");
    let r = if r.contains('e') { r } else { return s };
    // Rust: 1e-5, 1e20 → Python: 1e-05, 1e+20.
    let (mant, exp) = r.split_once('e').unwrap_or((&r, "0"));
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', exp),
    };
    format!("{mant}e{sign}{digits:0>2}")
}

/// A cell id: 8 hex characters, as newer Jupyter versions make them.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut x = t ^ N.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(std::process::id()) << 32;
    // splitmix64
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    format!("{:08x}", x as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Jupyter 7 writes a small notebook.
    const SAVED: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "a1b2c3d4",
   "metadata": {},
   "source": [
    "# Title\n",
    "\n",
    "Some *text* — ünïcode."
   ]
  },
  {
   "cell_type": "code",
   "execution_count": 2,
   "id": "e5f6a7b8",
   "metadata": {
    "scrolled": true
   },
   "outputs": [
    {
     "name": "stdout",
     "output_type": "stream",
     "text": [
      "hi\n",
      "there\n"
     ]
    },
    {
     "data": {
      "text/plain": [
       "3"
      ]
     },
     "execution_count": 2,
     "metadata": {},
     "output_type": "execute_result"
    }
   ],
   "source": [
    "print('hi')\n",
    "print('there')\n",
    "1 + 2"
   ]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "c9d0e1f2",
   "metadata": {},
   "outputs": [],
   "source": []
  }
 ],
 "metadata": {
  "kernelspec": {
   "display_name": "Python 3 (ipykernel)",
   "language": "python",
   "name": "python3"
  },
  "language_info": {
   "name": "python",
   "version": "3.12.1"
  },
  "x": 1e-05
 },
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

    #[test]
    fn reads_and_writes_back_unchanged() {
        let nb = Notebook::parse(SAVED).unwrap();
        assert_eq!(nb.cells.len(), 3);
        assert_eq!(nb.cells[0].kind, CellKind::Markdown);
        assert_eq!(nb.cells[0].source, "# Title\n\nSome *text* — ünïcode.");
        assert_eq!(nb.cells[1].source, "print('hi')\nprint('there')\n1 + 2");
        assert_eq!(nb.cells[1].execution_count, Some(2));
        assert_eq!(nb.cells[1].outputs.len(), 2);
        assert_eq!(nb.cells[1].id(), Some("e5f6a7b8"));
        assert_eq!(nb.cells[2].source, "");
        assert_eq!(nb.language(), "python");
        assert!(nb.has_ids());
        assert_eq!(nb.to_text(), SAVED);
    }

    #[test]
    fn kernel_strings_are_saved_as_lines() {
        let mut nb = Notebook::parse(SAVED).unwrap();
        nb.cells[2].source = "x = 1\nx".into();
        nb.cells[2].execution_count = Some(3);
        nb.cells[2].outputs = vec![
            serde_json::json!({"output_type": "stream", "name": "stdout", "text": "a\nb\n"}),
            serde_json::json!({"output_type": "display_data", "metadata": {}, "data": {"text/plain": "1\n2", "image/png": "iVBORw0KGgo=\n"}}),
        ];
        let back = Notebook::parse(&nb.to_text()).unwrap();
        assert_eq!(back.to_text(), nb.to_text());
        let text = nb.to_text();
        assert!(text.contains("\"text\": [\n      \"a\\n\",\n      \"b\\n\"\n     ]"), "{text}");
        assert!(text.contains("\"image/png\": \"iVBORw0KGgo=\\n\""), "{text}");
        assert!(text.contains("\"text/plain\": [\n       \"1\\n\",\n       \"2\"\n      ]"), "{text}");
        assert_eq!(back.cells[2].source, "x = 1\nx");
        assert_eq!(multiline(&back.cells[2].outputs[0]["text"]), "a\nb\n");
    }

    #[test]
    fn markdown_cells_have_no_outputs_field() {
        let nb = Notebook::parse(SAVED).unwrap();
        let v = nb.cells[0].to_json();
        assert!(v.get("outputs").is_none() && v.get("execution_count").is_none());
    }

    #[test]
    fn empty_file_is_a_new_notebook() {
        let nb = Notebook::parse("").unwrap();
        assert_eq!(nb.cells.len(), 1);
        assert_eq!(nb.cells[0].kind, CellKind::Code);
        assert_eq!(nb.cells[0].id().map(str::len), Some(8));
        let again = Notebook::parse(&nb.to_text()).unwrap();
        assert_eq!(again, nb);
    }

    #[test]
    fn refuses_what_is_not_a_notebook() {
        assert!(Notebook::parse("[1]").unwrap_err().contains("not a JSON object"));
        assert!(Notebook::parse("{\"cells\": []}").unwrap_err().contains("no nbformat"));
        assert!(Notebook::parse("{\"nbformat\": 3, \"worksheets\": []}").unwrap_err().contains("nbformat 3"));
        assert!(Notebook::parse("{\"nbformat\": 4, \"cells\": [{\"cell_type\": \"x\"}]}").unwrap_err().contains("unknown cell type"));
        assert!(Notebook::parse("{").unwrap_err().starts_with("not a notebook"));
    }

    #[test]
    fn ids_differ() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|i| i.len() == 8 && i.chars().all(|c| c.is_ascii_hexdigit())));
    }

    #[test]
    fn python_floats() {
        let n = |f: f64| python_number(&serde_json::Number::from_f64(f).unwrap());
        assert_eq!(n(1e-5), "1e-05");
        assert_eq!(n(1e20), "1e+20");
        assert_eq!(n(0.5), "0.5");
        assert_eq!(n(1.5e-7), "1.5e-07");
    }
}
