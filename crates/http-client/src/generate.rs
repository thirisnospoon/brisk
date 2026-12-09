//! A request for a route of the Endpoints window, appended to `requests.http`.

/// Path parameters become variables: Django and Flask `<int:pk>` / `<pk>`, FastAPI and
/// Starlette `{item_id}` / `{path:path}`. Returns the path and the variables' names.
pub fn path_params(path: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(path.len());
    let mut names = Vec::new();
    let mut rest = path;
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        let close = if rest.as_bytes()[i] == b'<' { '>' } else { '}' };
        let Some(j) = rest[i..].find(close) else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let inner = &rest[i + 1..i + j];
        // `<int:pk>` names the converter first; `{path:path}` names the parameter first.
        let name = if close == '>' { inner.rsplit(':').next() } else { inner.split(':').next() }.unwrap_or(inner).trim();
        if name.is_empty() {
            out.push_str(&rest[i..i + j + 1]);
        } else {
            out.push_str(&format!("{{{{{name}}}}}"));
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    (out, names)
}

/// The text of a request for `method path` against `base` (`http://127.0.0.1:8000`), to be
/// appended to a file: a `###` line, a variable with a sample value per path parameter, the
/// request line, and for methods with a body a JSON content type and an empty object.
pub fn request_text(method: &str, base: &str, path: &str) -> String {
    let method = if method.is_empty() || method.eq_ignore_ascii_case("ANY") || method.eq_ignore_ascii_case("WS") { "GET" } else { method };
    let method = method.to_ascii_uppercase();
    let (path, names) = path_params(path);
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    let mut s = format!("### {method} {path}\n");
    for n in &names {
        s.push_str(&format!("@{n} = 1\n"));
    }
    s.push_str(&format!("{method} {}{path}\n", base.trim_end_matches('/')));
    if matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
        s.push_str("Content-Type: application/json\n\n{}\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_of_each_framework() {
        assert_eq!(path_params("/polls/<int:pk>/results/"), ("/polls/{{pk}}/results/".to_string(), vec!["pk".to_string()]));
        assert_eq!(path_params("/items/{item_id}"), ("/items/{{item_id}}".to_string(), vec!["item_id".to_string()]));
        assert_eq!(path_params("/files/{file_path:path}"), ("/files/{{file_path}}".to_string(), vec!["file_path".to_string()]));
        assert_eq!(path_params("/u/<name>/<name>"), ("/u/{{name}}/{{name}}".to_string(), vec!["name".to_string()]));
        assert_eq!(path_params("/broken/<x"), ("/broken/<x".to_string(), vec![]));
    }

    #[test]
    fn request_texts() {
        assert_eq!(request_text("GET", "http://127.0.0.1:8000/", "/items/{id}"), "### GET /items/{{id}}\n@id = 1\nGET http://127.0.0.1:8000/items/{{id}}\n");
        assert_eq!(request_text("post", "http://h", "items"), "### POST /items\nPOST http://h/items\nContent-Type: application/json\n\n{}\n");
        assert!(request_text("", "http://h", "/").starts_with("### GET /\n"));
        let f = crate::parse(&request_text("GET", "http://h", "/a/{b}"));
        assert_eq!(f.requests.len(), 1);
        assert_eq!(f.vars[0].name, "b");
    }
}
