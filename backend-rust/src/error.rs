use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

pub type Result<T> = std::result::Result<T, Error>;
pub type Api = Result<Json<Value>>;
pub fn ok(data: Value) -> Api {
    Ok(Json(json!({"code":0,"message":"ok","data":data})))
}

#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);
impl Error {
    pub fn internal(e: impl std::fmt::Display) -> Self {
        eprintln!("MintPanel: {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "操作失败，请检查服务日志",
        )
    }
    pub fn invalid(msg: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, msg)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::internal(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::internal(e)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(json!({"code":self.0.as_u16(),"message":self.1,"data":null})),
        )
            .into_response()
    }
}
