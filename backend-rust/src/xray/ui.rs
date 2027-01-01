//! Immutable UI bundled with this worker. No node data or filesystem input.
use super::{hash, json, Result, Value};
use base64::{engine::general_purpose::STANDARD, Engine};

const UI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/xray-ui.gz"));
const DIGEST: &str = include_str!(concat!(env!("OUT_DIR"), "/xray-ui.sha256"));

pub(super) fn manifest() -> Option<Value> {
    (!UI.is_empty()).then(|| json!({"api":1, "sha256":DIGEST}))
}

pub(crate) fn bundle() -> Result<Value> {
    let mut data = manifest().ok_or((503, "此插件未包含管理页面"))?;
    if hash(UI) != DIGEST {
        return Err((503, "管理页面校验失败"));
    }
    data["gzip"] = Value::String(STANDARD.encode(UI));
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn embedded_page_matches_manifest() {
        if UI.is_empty() {
            assert!(manifest().is_none() && bundle().is_err());
            return;
        }
        let mut response = bundle().unwrap();
        let payload = response["gzip"].take();
        response.as_object_mut().unwrap().remove("gzip");
        assert_eq!(Some(response), manifest());
        let bytes = STANDARD.decode(payload.as_str().unwrap()).unwrap();
        assert_eq!(hash(&bytes), DIGEST);
        let mut js = String::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take(2 * 1024 * 1024 + 1)
            .read_to_string(&mut js)
            .unwrap();
        assert!(js.len() <= 2 * 1024 * 1024 && js.contains("mount"));
    }
}
