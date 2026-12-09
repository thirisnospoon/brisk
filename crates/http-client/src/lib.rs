//! HTTP Client for `.http` and `.rest` files, as in PyCharm: the requests in the file
//! ([`parse`]), `{{variables}}` from the file and its environment files ([`vars`]), sending
//! one ([`client`]), drawing its response ([`body`]) and keeping the last responses
//! ([`history`]). Highlighting of the file is in [`highlight`].

pub mod body;
pub mod client;
pub mod generate;
pub mod highlight;
pub mod history;
pub mod parse;
pub mod vars;

pub use client::{send, Cancel, Prepared, Response};
pub use parse::{parse, HttpFile, Request};
pub use vars::Envs;

use std::path::Path;

/// `.http` and `.rest` files.
pub fn is_http_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("http") || e.eq_ignore_ascii_case("rest"))
}

/// Request `ix` of `file` ready to send: variables substituted (file variables above it, then
/// environment `env`), `< file` parts read relative to `dir`, the tags' timeouts applied.
pub fn prepare(file: &HttpFile, ix: usize, envs: &Envs, env: Option<&str>, dir: &Path) -> Result<Prepared, String> {
    let r = file.requests.get(ix).ok_or("No such request")?;
    let scope = vars::Scope { file: &file.vars, before_line: r.line, envs, env };
    let url = scope.substitute(&r.url)?;
    let mut headers = Vec::with_capacity(r.headers.len());
    for (k, v) in &r.headers {
        headers.push((scope.substitute(k)?, scope.substitute(v)?));
    }
    let mut body = Vec::new();
    for part in &r.body {
        match part {
            parse::BodyPart::Text(t) => body.extend_from_slice(scope.substitute(t)?.as_bytes()),
            parse::BodyPart::File(p) => {
                let p = scope.substitute(p)?;
                let path = dir.join(&p);
                body.extend(std::fs::read(&path).map_err(|e| format!("Cannot read {p} for the body: {e}"))?);
            }
        }
    }
    Ok(Prepared {
        method: r.method.clone(),
        url,
        headers,
        body,
        follow_redirects: !r.no_redirect,
        timeout: r.timeout.unwrap_or(client::DEFAULT_TIMEOUT),
        connect_timeout: r.connect_timeout.unwrap_or(client::DEFAULT_CONNECT_TIMEOUT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_with_variables_and_files() {
        let dir = std::env::temp_dir().join(format!("litebrisk-http-prep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.json"), "{\"from\": \"file\"}").unwrap();
        std::fs::write(dir.join(vars::ENV_FILE), r#"{"dev": {"host": "127.0.0.1:9"}}"#).unwrap();
        let f = parse("@id = 7\n### one\n# @timeout 3\nPOST http://{{host}}/items/{{id}}\nX-Id: {{id}}\n\nhead\n< ./data.json\n");
        let envs = Envs::load(&dir);
        let p = prepare(&f, 0, &envs, Some("dev"), &dir).unwrap();
        assert_eq!(p.url, "http://127.0.0.1:9/items/7");
        assert_eq!(p.headers, [("X-Id".to_string(), "7".to_string())]);
        assert_eq!(String::from_utf8(p.body).unwrap(), "head\n{\"from\": \"file\"}");
        assert_eq!(p.timeout, std::time::Duration::from_secs(3));
        assert!(prepare(&f, 0, &envs, None, &dir).unwrap_err().contains("{{host}}"));
        assert!(is_http_path(Path::new("a/requests.HTTP")) && is_http_path(Path::new("x.rest")) && !is_http_path(Path::new("http")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
