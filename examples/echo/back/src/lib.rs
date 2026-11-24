use laplace_back_api::http::{Request, Response};
use laplace_back_api::{Lapp, Router, front};

struct Echo;

impl Lapp for Echo {
    fn handle(request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        Router::new().fallback(echo).handle(request)
    }

    /// Pushes the message of the window — the values of its form, as the `back-channel` extension
    /// sends them — back into its `#pushes` list.
    fn on_message(message: Vec<u8>) {
        let mut text = serde_json::from_slice::<serde_json::Value>(&message)
            .ok()
            .and_then(|values| values["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| String::from_utf8_lossy_owned(message));
        escape(&mut text);
        let fragment = format!(r#"<div id="pushes" hx-swap-oob="afterbegin"><div>Pushed: {text}</div></div>"#);
        if let Err(err) = front::send_text(&fragment) {
            eprintln!("Failed to push the message back: {err}");
        }
    }
}

fn escape(text: &mut String) {
    while let Some(pos) = text.find(['&', '<', '>', '"']) {
        text.replace_range(pos..pos + 1, match &text[pos..pos + 1] {
            "&" => "&amp;",
            "<" => "&lt;",
            ">" => "&gt;",
            "\"" => "&quot;",
            _ => continue,
        });
    }
}

/// Answers with the URI of the request and its headers.
fn echo(request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let uri = request.uri();
    let body = format!(
        "Echo {}://{}/{}",
        uri.scheme_str().unwrap_or_default(),
        uri.authority().map(ToString::to_string).unwrap_or_default(),
        uri.path_and_query().map(ToString::to_string).unwrap_or_default(),
    );

    let (parts, _) = request.into_parts();
    let mut response = Response::new(body.into_bytes());
    *response.version_mut() = parts.version;
    *response.headers_mut() = parts.headers;
    response
}

laplace_back_api::export!(Echo);
