use std::{env, fs, path::PathBuf};

/// Extract all valid non-empty SPA route slugs from `routes.json` without extra build-deps.
/// Format:
/// `{ "paths": { "<label>": "<slug>", ... }, "aliases": { "<alias>": "<label>", ... } }`
fn parse_spa_routes(json: &str) -> Vec<String> {
    fn extract_section<'a>(src: &'a str, key: &str) -> &'a str {
        let needle = format!("\"{key}\"");
        let Some(pos) = src.find(&needle) else {
            return "";
        };
        let rest = &src[pos + needle.len()..];
        let Some(open) = rest.find('{') else {
            return "";
        };
        let body = &rest[open + 1..];
        let mut depth = 1usize;
        let mut in_str = false;
        let mut esc = false;
        for (i, ch) in body.char_indices() {
            if in_str {
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
            } else {
                match ch {
                    '"' => in_str = true,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return &body[..i];
                        }
                    }
                    _ => {}
                }
            }
        }
        panic!("unterminated JSON object for section `{key}` in routes.json");
    }

    fn parse_string_pairs(section: &str) -> Vec<(String, String)> {
        let mut tokens = Vec::new();
        let mut chars = section.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '"' {
                let mut buf = String::new();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        if let Some(escaped) = chars.next() {
                            buf.push(escaped);
                        }
                    } else if ch == '"' {
                        break;
                    } else {
                        buf.push(ch);
                    }
                }
                tokens.push(buf);
            }
        }
        assert!(
            tokens.len() % 2 == 0,
            "malformed key/value pair count in routes.json"
        );
        tokens
            .chunks_exact(2)
            .map(|pair| (pair[0].clone(), pair[1].clone()))
            .collect()
    }

    let valid_slug = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !s.starts_with('-')
            && !s.ends_with('-')
    };

    let mut out = Vec::new();
    let mut push_slug = |slug: String| {
        if slug.is_empty() {
            return;
        }
        assert!(
            valid_slug(&slug),
            "invalid SPA route slug `{slug}` in routes.json"
        );
        let route = format!("/{slug}");
        if !out.contains(&route) {
            out.push(route);
        }
    };

    for (_label, slug) in parse_string_pairs(extract_section(json, "paths")) {
        push_slug(slug);
    }
    for (alias, _target) in parse_string_pairs(extract_section(json, "aliases")) {
        push_slug(alias);
    }
    assert!(!out.is_empty(), "routes.json produced no SPA routes");
    out
}

fn main() {
    println!("cargo:rerun-if-env-changed=ARMGUARD_WEB_DIR");
    let mut assets = String::new();
    let mut routes_json_path: Option<PathBuf> = None;

    if let Some(dir) = env::var_os("ARMGUARD_WEB_DIR") {
        let dir = PathBuf::from(dir)
            .canonicalize()
            .expect("frontend build directory");
        println!("cargo:rerun-if-changed={}", dir.display());
        assert!(dir.join("index.html").is_file(), "missing web entry");
        let manifest = dir.join("routes.json");
        assert!(
            manifest.is_file(),
            "missing routes.json in ARMGUARD_WEB_DIR (rebuild frontend with `npm run build:v1`)"
        );
        routes_json_path = Some(manifest);
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_file() {
                continue;
            }
            let name = entry.file_name().into_string().unwrap();
            let mime = match name.as_str() {
                "index.html" => "text/html; charset=utf-8",
                "favicon.svg" => "image/svg+xml",
                n if n.ends_with(".js") => "text/javascript; charset=utf-8",
                n if n.ends_with(".css") => "text/css; charset=utf-8",
                _ => continue,
            };
            let url = if name == "index.html" {
                "/".to_owned()
            } else {
                format!("/{name}")
            };
            assets.push_str(&format!(
                "({url:?},{mime:?},include_bytes!({:?})),\n",
                entry.path()
            ));
        }
    } else {
        let fallback = PathBuf::from("../frontend/src/v1/routes.json");
        if fallback.is_file() {
            routes_json_path = Some(fallback.canonicalize().unwrap());
        }
    }

    let spa_routes = match routes_json_path {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", path.display());
            let raw = fs::read_to_string(&path).expect("read routes.json");
            parse_spa_routes(&raw)
        }
        None => Vec::new(),
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Keep plain cargo checks usable without Node. Packaging explicitly requires the UI.
    let ui = PathBuf::from("../frontend/dist-xray");
    println!("cargo:rerun-if-changed={}", ui.join("ui.gz").display());
    println!("cargo:rerun-if-changed={}", ui.join("ui.sha256").display());
    let (bytes, digest) = if ui.join("ui.gz").is_file() {
        let bytes = fs::read(ui.join("ui.gz")).expect("read compressed Xray page");
        let digest = fs::read_to_string(ui.join("ui.sha256")).expect("read Xray page digest");
        assert!((1..=512 * 1024).contains(&bytes.len()));
        assert!(digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()));
        (bytes, digest)
    } else {
        (Vec::new(), String::new())
    };
    fs::write(out_dir.join("xray-ui.gz"), bytes).unwrap();
    fs::write(out_dir.join("xray-ui.sha256"), digest).unwrap();
    fs::write(out_dir.join("assets.rs"), format!("&[{assets}]")).unwrap();
    let mut spa_code = String::from("&[\n");
    for route in &spa_routes {
        spa_code.push_str(&format!("    {route:?},\n"));
    }
    spa_code.push_str("]\n");
    fs::write(out_dir.join("spa_routes.rs"), spa_code).unwrap();
}
