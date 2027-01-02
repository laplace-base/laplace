//! The bytes a command is given as its body, and the bytes it answers with. Where the IPC carries a
//! raw body they go as they are. Not every IPC does — on Android none — and the message of the
//! webview is then JSON: the bytes turn into `{"base64": "…"}` in it, and the answer to such a
//! command is the same object, so that no side gets an array of numbers.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize as _;
use tauri::ipc::{InvokeBody, InvokeResponseBody};

/// The key of the JSON body of a command with its bytes in base64.
pub const BASE64_BODY_KEY: &str = "base64";

const NOT_BYTES_MESSAGE: &str = "The body of the command is not bytes";

/// How the bytes of a command have come, which is how its answer goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carrier {
    Raw,
    /// JSON with the bytes in base64.
    Json,
}

impl Carrier {
    pub fn of(body: &InvokeBody) -> Self {
        match body {
            InvokeBody::Raw(_) => Self::Raw,
            InvokeBody::Json(_) => Self::Json,
        }
    }

    /// `bytes` as the answer of a command.
    pub fn answer(self, bytes: Vec<u8>) -> InvokeResponseBody {
        match self {
            Self::Raw => InvokeResponseBody::Raw(bytes),
            Self::Json => {
                let mut answer = String::with_capacity(bytes.len().div_ceil(3) * 4 + BASE64_BODY_KEY.len() + 8);
                answer.push_str("{\"");
                answer.push_str(BASE64_BODY_KEY);
                answer.push_str("\":\"");
                STANDARD.encode_string(bytes, &mut answer);
                answer.push_str("\"}");
                InvokeResponseBody::Json(answer)
            },
        }
    }
}

/// The bytes of the body of a command: raw, or `{"base64": "…"}` of a JSON message. An array of
/// numbers, which is what a `Uint8Array` becomes in that JSON by itself, is taken too.
pub fn bytes(body: &InvokeBody) -> Result<Vec<u8>, String> {
    bytes_within(body, usize::MAX)
}

/// [`bytes`], if they are not more than `max_len`: told before they are copied or decoded.
pub fn bytes_within(body: &InvokeBody, max_len: usize) -> Result<Vec<u8>, String> {
    let too_long = |len: usize| format!("The body of the command is {len} bytes long: the most is {max_len} bytes");

    match body {
        InvokeBody::Raw(bytes) if bytes.len() > max_len => Err(too_long(bytes.len())),
        InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        InvokeBody::Json(value) => match value.get(BASE64_BODY_KEY) {
            Some(encoded) => {
                let encoded = encoded
                    .as_str()
                    .ok_or_else(|| format!("{NOT_BYTES_MESSAGE}: base64 is not a string"))?;
                // Three bytes of every four characters, less the padding.
                let padding = encoded.bytes().rev().take(2).filter(|byte| *byte == b'=').count();
                let len = (encoded.len() / 4 * 3).saturating_sub(padding);
                if len > max_len {
                    return Err(too_long(len));
                }
                let bytes = STANDARD
                    .decode(encoded)
                    .map_err(|err| format!("{NOT_BYTES_MESSAGE}: {err}"))?;
                if bytes.len() > max_len {
                    return Err(too_long(bytes.len()));
                }
                Ok(bytes)
            },
            None => match value.as_array() {
                Some(numbers) if numbers.len() > max_len => Err(too_long(numbers.len())),
                _ => Vec::<u8>::deserialize(value).map_err(|err| format!("{NOT_BYTES_MESSAGE}: {err}")),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_bytes_raw_or_as_json() {
        assert_eq!(bytes(&InvokeBody::Raw(vec![1, 2, 255])), Ok(vec![1, 2, 255]));
        assert_eq!(
            bytes(&InvokeBody::Json(serde_json::json!([1, 2, 255]))),
            Ok(vec![1, 2, 255])
        );
        assert_eq!(bytes(&InvokeBody::Json(serde_json::json!([]))), Ok(Vec::new()));
        assert_eq!(
            bytes(&InvokeBody::Json(serde_json::json!({ "base64": "AQL/" }))),
            Ok(vec![1, 2, 255])
        );
        assert_eq!(
            bytes(&InvokeBody::Json(serde_json::json!({ "base64": "" }))),
            Ok(Vec::new())
        );

        for not_bytes in [
            serde_json::json!({ "a": 1 }),
            serde_json::json!([1, 256]),
            serde_json::json!("lar"),
            serde_json::json!({ "base64": "not base64!" }),
            serde_json::json!({ "base64": 1 }),
        ] {
            assert!(bytes(&InvokeBody::Json(not_bytes.clone())).is_err(), "{not_bytes}");
        }
    }

    #[test]
    fn body_longer_than_the_most_is_refused() {
        let four = || {
            [
                InvokeBody::Raw(vec![1, 2, 3, 4]),
                InvokeBody::Json(serde_json::json!({ "base64": "AQIDBA==" })),
                InvokeBody::Json(serde_json::json!([1, 2, 3, 4])),
            ]
        };

        for body in four() {
            assert_eq!(bytes_within(&body, 4), Ok(vec![1, 2, 3, 4]), "{body:?}");
            let refused = bytes_within(&body, 3).unwrap_err();
            assert!(refused.contains("4 bytes long: the most is 3 bytes"), "{refused}");
        }
        assert_eq!(bytes_within(&InvokeBody::Raw(Vec::new()), 0), Ok(Vec::new()));
    }

    #[test]
    fn answer_goes_back_the_way_the_bytes_have_come() {
        let every_byte: Vec<u8> = (0..=u8::MAX).collect();

        let raw = Carrier::of(&InvokeBody::Raw(Vec::new()));
        assert_eq!(raw, Carrier::Raw);
        assert!(matches!(raw.answer(every_byte.clone()), InvokeResponseBody::Raw(bytes) if bytes == every_byte));

        let json = Carrier::of(&InvokeBody::Json(serde_json::json!({ "base64": "" })));
        assert_eq!(json, Carrier::Json);
        for sent in [every_byte, vec![1], Vec::new()] {
            let InvokeResponseBody::Json(answer) = json.answer(sent.clone()) else {
                panic!("not JSON");
            };
            // What the window reads is what a command is given.
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(bytes(&InvokeBody::Json(answer)), Ok(sent));
        }
    }
}
