use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=ARMGUARD_WEB_DIR");
    let mut routes = String::new();
    if let Some(dir) = env::var_os("ARMGUARD_WEB_DIR") {
        let dir = PathBuf::from(dir)
            .canonicalize()
            .expect("frontend build directory");
        println!("cargo:rerun-if-changed={}", dir.display());
        assert!(dir.join("index.html").is_file(), "missing web entry");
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
            routes.push_str(&format!(
                "({url:?},{mime:?},include_bytes!({:?})),\n",
                entry.path()
            ));
        }
    }
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("assets.rs"),
        format!("&[{routes}]"),
    )
    .unwrap();
}
