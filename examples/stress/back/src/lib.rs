//! A test backend:
//! - loops forever on /loop
//! - runs out of memory on /alloc
//! - tells the last init version on /previous
//! - prints on /print
//! - panics on /panic
//! - writes `/<file>` of its data directory on /write/<file>, reads it on /read/<file>
//! - sends `<method>` (GET by default) to `<url>` on /fetch?url=<url>&method=<method> and tells the status and the body
//!   of the answer
//! - pushes `pushed` to its window on /push and tells how it went; sends a message of the window back as `echo:
//!   <message>`

use std::fs;
use std::hint::black_box;
use std::sync::Mutex;

use laplace_back_api::http::{Request, Response};
use laplace_back_api::{Lapp, api_path, front, http_client};

/// The `previous_version` the last `init` was given.
static PREVIOUS_VERSION: Mutex<Option<String>> = Mutex::new(None);

struct Stress;

impl Lapp for Stress {
    fn init(previous_version: Option<String>) -> Result<(), String> {
        if previous_version.as_deref() == Some("fail") {
            return Err("init is told to fail".into());
        }
        *PREVIOUS_VERSION.lock().unwrap() = previous_version;
        Ok(())
    }

    fn on_message(message: Vec<u8>) {
        let mut echo = b"echo: ".to_vec();
        echo.extend(message);
        if let Err(err) = front::send(&echo) {
            eprintln!("No echo of the message: {err}");
        }
    }

    fn handle(request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let body = match api_path(request.uri().path()) {
            Some("/loop") =>
            {
                #[allow(clippy::empty_loop)]
                loop {}
            },
            Some("/alloc") => {
                let memory = vec![1u8; 1 << 30];
                black_box(&memory);
                "ok".into()
            },
            Some("/previous") => PREVIOUS_VERSION
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| "none".into()),
            Some("/print") => {
                println!("stress stdout line");
                eprint!("stress stderr ");
                eprintln!("line");
                // Unbuffered, unlike stdout: the host gets the tail without a line break.
                eprint!("stress stderr tail");
                "ok".into()
            },
            Some("/panic") => panic!("stress is told to panic"),
            Some(path) if path.starts_with("/write/") => {
                let file = &path["/write".len()..];
                match fs::write(file, "written by stress") {
                    Ok(()) => "ok".into(),
                    Err(err) => format!("error: {err}"),
                }
            },
            Some(path) if path.starts_with("/read/") => {
                fs::read_to_string(&path["/read".len()..]).unwrap_or_else(|err| format!("error: {err}"))
            },
            Some("/fetch") => fetch(request.uri().query().unwrap_or_default()),
            Some("/push") => match front::send_text("pushed") {
                Ok(()) => "ok".into(),
                Err(err) => format!("error: {err}"),
            },
            _ => "ok".into(),
        };

        Response::new(body.into_bytes())
    }
}

/// `url` and `method` of the query are taken as they are, without percent-decoding.
fn fetch(query: &str) -> String {
    let param = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };

    let request = Request::builder()
        .method(param("method").unwrap_or("GET"))
        .uri(param("url").unwrap_or_default())
        .body(Vec::new());

    match request.map_err(|err| err.to_string()) {
        Ok(request) => match http_client::send(request) {
            Ok(response) => format!(
                "{} {}",
                response.status().as_u16(),
                String::from_utf8_lossy(response.body())
            ),
            Err(err) if err.is_denied() => format!("denied: {err}"),
            Err(err) => format!("error: {err}"),
        },
        Err(err) => format!("error: {err}"),
    }
}

laplace_back_api::export!(Stress);
