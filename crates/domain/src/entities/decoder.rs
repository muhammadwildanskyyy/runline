use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecodedKind {
    Jwt,
    UnixTimestamp,
    Base64,
    UrlEncoded,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedClip {
    pub kind: DecodedKind,
    pub summary: String,
    pub formatted_output: String,
    pub expires_at_epoch_secs: Option<i64>,
}
