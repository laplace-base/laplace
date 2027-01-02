//! A request or a response as bytes: the way it goes between the window of a lapp and the host,
//! without JSON around its body.
//!
//! ```text
//! [ length of the head: u32, little-endian ][ head: JSON ][ body ]
//! ```
//!
//! The head is the request or the response without its body — the method, the URI, the version and
//! the headers, or the status, the version and the headers. The body is what is left, as it is.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::http::{Header, Method, Request, Response, StatusCode, Uri, Version};

/// The longest head: the URI and the headers of a request are far shorter.
pub const MAX_HEAD_LEN: usize = 1 << 20;

/// The bytes before the head: its length.
const PREFIX_LEN: usize = size_of::<u32>();

/// The most a frame is longer than its body.
pub const MAX_OVERHEAD: usize = PREFIX_LEN + MAX_HEAD_LEN;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FrameError {
    /// The bytes end before the head does.
    #[error("the frame of {len} bytes ends before its head: {needed} bytes are needed")]
    Truncated { len: usize, needed: usize },

    #[error("the head of the frame is {0} bytes long, more than {MAX_HEAD_LEN}")]
    HeadTooLong(usize),

    /// The head is not the JSON of a request or of a response.
    #[error("the head of the frame is not read: {0}")]
    Head(String),
}

#[derive(Deserialize, Serialize)]
struct RequestHead {
    #[serde(with = "http_serde::method")]
    method: Method,
    #[serde(with = "http_serde::uri")]
    uri: Uri,
    #[serde(with = "http_serde::version")]
    version: Version,
    headers: Vec<Header>,
}

#[derive(Deserialize, Serialize)]
struct ResponseHead {
    #[serde(with = "http_serde::status_code")]
    status: StatusCode,
    #[serde(with = "http_serde::version")]
    version: Version,
    headers: Vec<Header>,
}

fn encode(head: &impl Serialize, body: &[u8]) -> Result<Vec<u8>, FrameError> {
    let head = serde_json::to_vec(head).map_err(|err| FrameError::Head(err.to_string()))?;
    if head.len() > MAX_HEAD_LEN {
        return Err(FrameError::HeadTooLong(head.len()));
    }

    let mut frame = Vec::with_capacity(PREFIX_LEN + head.len() + body.len());
    frame.extend_from_slice(&(head.len() as u32).to_le_bytes());
    frame.extend_from_slice(&head);
    frame.extend_from_slice(body);
    Ok(frame)
}

/// The head of `frame` and its body: the frame itself, with the head taken off in place.
fn decode<Head: for<'de> Deserialize<'de>>(mut frame: Vec<u8>) -> Result<(Head, Vec<u8>), FrameError> {
    let truncated = |needed| FrameError::Truncated {
        len: frame.len(),
        needed,
    };

    let prefix = frame.first_chunk::<PREFIX_LEN>().ok_or_else(|| truncated(PREFIX_LEN))?;
    let head_len = u32::from_le_bytes(*prefix) as usize;
    if head_len > MAX_HEAD_LEN {
        return Err(FrameError::HeadTooLong(head_len));
    }
    let body_start = PREFIX_LEN + head_len;
    let head = frame.get(PREFIX_LEN..body_start).ok_or_else(|| truncated(body_start))?;
    let head = serde_json::from_slice(head).map_err(|err| FrameError::Head(err.to_string()))?;

    frame.drain(..body_start);
    Ok((head, frame))
}

pub fn encode_request(request: &Request) -> Result<Vec<u8>, FrameError> {
    let head = RequestHead {
        method: request.method.clone(),
        uri: request.uri.clone(),
        version: request.version,
        headers: request.headers.clone(),
    };
    encode(&head, &request.body)
}

pub fn decode_request(frame: Vec<u8>) -> Result<Request, FrameError> {
    let (head, body): (RequestHead, _) = decode(frame)?;
    Ok(Request {
        method: head.method,
        uri: head.uri,
        version: head.version,
        headers: head.headers,
        body,
    })
}

pub fn encode_response(response: &Response) -> Result<Vec<u8>, FrameError> {
    let head = ResponseHead {
        status: response.status,
        version: response.version,
        headers: response.headers.clone(),
    };
    encode(&head, &response.body)
}

pub fn decode_response(frame: Vec<u8>) -> Result<Response, FrameError> {
    let (head, body): (ResponseHead, _) = decode(frame)?;
    Ok(Response {
        status: head.status,
        version: head.version,
        headers: head.headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_byte() -> Vec<u8> {
        (0..=u8::MAX).chain((0..=u8::MAX).rev()).collect()
    }

    fn header(name: &str, value: &[u8]) -> Header {
        Header {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn request_goes_through_a_frame_as_it_is() {
        let request = Request {
            method: Method::PUT,
            uri: "/api/records/1?name=%D0%B7%D0%B0%D0%BF%D0%B8%D1%81%D1%8C"
                .parse()
                .unwrap(),
            version: Version::HTTP_11,
            headers: vec![
                header("content-type", b"audio/wav"),
                header("x-binary", &[0, 255, b'"', b'\n']),
            ],
            body: every_byte(),
        };

        let frame = encode_request(&request).unwrap();
        // The body is the end of the frame, byte for byte.
        assert!(frame.ends_with(&request.body));
        let head_len = u32::from_le_bytes(*frame.first_chunk().unwrap()) as usize;
        assert_eq!(frame.len(), PREFIX_LEN + head_len + request.body.len());
        assert!(frame.len() <= request.body.len() + MAX_OVERHEAD);

        let decoded = decode_request(frame).unwrap();
        assert_eq!(decoded.method, request.method);
        assert_eq!(decoded.uri, request.uri);
        assert_eq!(decoded.version, request.version);
        assert_eq!(decoded.body, request.body);
        let headers = |request: &Request| {
            request
                .headers
                .iter()
                .map(|header| (header.name.clone(), header.value.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(headers(&decoded), headers(&request));

        // No body, no headers.
        let empty = Request::get("/api/list").build().unwrap();
        let decoded = decode_request(encode_request(&empty).unwrap()).unwrap();
        assert_eq!((decoded.method, decoded.uri.path()), (Method::GET, "/api/list"));
        assert!(decoded.headers.is_empty() && decoded.body.is_empty());
    }

    #[test]
    fn response_goes_through_a_frame_as_it_is() {
        let response = Response {
            status: StatusCode::NOT_FOUND,
            version: Version::HTTP_2,
            headers: vec![header("content-type", b"application/octet-stream")],
            body: every_byte(),
        };

        let frame = encode_response(&response).unwrap();
        assert!(frame.ends_with(&response.body));
        let decoded = decode_response(frame).unwrap();
        assert_eq!(decoded.status, response.status);
        assert_eq!(decoded.version, response.version);
        assert_eq!(decoded.headers[0].name, "content-type");
        assert_eq!(decoded.headers[0].value, b"application/octet-stream");
        assert_eq!(decoded.body, response.body);

        let empty = Response {
            status: StatusCode::NO_CONTENT,
            version: Version::HTTP_11,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let decoded = decode_response(encode_response(&empty).unwrap()).unwrap();
        assert_eq!(decoded.status, StatusCode::NO_CONTENT);
        assert!(decoded.body.is_empty());
    }

    /// The frames of `webassets/vendor/laplace/front-api.js`, which writes and reads them without
    /// this crate: the head as that module makes it, and the head it is given.
    #[test]
    fn head_is_what_the_javascript_module_writes_and_reads() {
        let head = concat!(
            r#"{"method":"POST","uri":"/api/x?a=1","version":"HTTP/1.1","#,
            r#""headers":[{"name":"content-type","value":[97,117,100,105,111]}]}"#
        );
        let mut frame = (head.len() as u32).to_le_bytes().to_vec();
        frame.extend(head.as_bytes());
        frame.extend([0, 1, 255]);

        let request = decode_request(frame).unwrap();
        assert_eq!(request.method, Method::POST);
        assert_eq!(request.uri, "/api/x?a=1");
        assert_eq!(request.version, Version::HTTP_11);
        assert_eq!(request.headers[0].name, "content-type");
        assert_eq!(request.headers[0].value, b"audio");
        assert_eq!(request.body, [0, 1, 255]);

        let response = Response {
            status: StatusCode::NOT_FOUND,
            version: Version::HTTP_11,
            headers: vec![header("a", &[1, 255])],
            body: vec![9, 0, 255],
        };
        let frame = encode_response(&response).unwrap();
        let head_len = u32::from_le_bytes(*frame.first_chunk().unwrap()) as usize;
        assert_eq!(
            str::from_utf8(&frame[PREFIX_LEN..PREFIX_LEN + head_len]).unwrap(),
            r#"{"status":404,"version":"HTTP/1.1","headers":[{"name":"a","value":[1,255]}]}"#
        );
        assert_eq!(frame[PREFIX_LEN + head_len..], [9, 0, 255]);
    }

    #[test]
    fn what_is_not_a_frame_is_told() {
        let frame = encode_request(&Request::get("/api/list").build().unwrap()).unwrap();

        assert_eq!(decode_request(Vec::new()).unwrap_err(), FrameError::Truncated {
            len: 0,
            needed: 4
        });
        assert_eq!(decode_request(vec![1, 0, 0]).unwrap_err(), FrameError::Truncated {
            len: 3,
            needed: 4
        });
        // The head is cut.
        assert!(matches!(
            decode_request(frame[..frame.len() - 1].to_vec()).unwrap_err(),
            FrameError::Truncated { .. }
        ));
        // A length that is no length of a head.
        assert_eq!(
            decode_request(vec![255; 16]).unwrap_err(),
            FrameError::HeadTooLong(u32::MAX as usize)
        );
        // A head that is no head, or the one of the other kind.
        let mut not_json = 5u32.to_le_bytes().to_vec();
        not_json.extend(b"hello body");
        assert!(matches!(decode_request(not_json).unwrap_err(), FrameError::Head(_)));
        assert!(matches!(decode_response(frame).unwrap_err(), FrameError::Head(_)));

        // A head that is too long is not sent.
        let mut request = Request::get("/api/list").build().unwrap();
        request.headers.push(header("x-long", &vec![b'a'; MAX_HEAD_LEN]));
        assert!(matches!(
            encode_request(&request).unwrap_err(),
            FrameError::HeadTooLong(_)
        ));
    }
}
