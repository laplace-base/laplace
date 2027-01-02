//! A test backend:
//! - loops forever on /loop
//! - sleeps for `<ms>` milliseconds on /sleep?ms=<ms> and tells so
//! - runs an endless database query on /query and tells how it has ended
//! - computes for `<n>` steps on /compute?n=<n> and tells the result
//! - counts its calls on /count: the number is of the instance, in its memory
//! - runs out of memory on /alloc
//! - tells the versions `init` was given, of the last run and of the manifest, on /versions; its `init` fails with the
//!   last run version `fail` and takes `<ms>` milliseconds with `sleep-<ms>`
//! - prints on /print
//! - panics on /panic
//! - writes `/<file>` of its data directory on /write/<file>, reads it on /read/<file>
//! - sends `<method>` (GET by default) to `<url>` on /fetch?url=<url>&method=<method> and tells the status and the body
//!   of the answer
//! - answers with the body of the request on /echo, with its length on /size, with `<n>` bytes on /bytes?n=<n> — the
//!   byte `i` is `i % 251`
//! - pushes `pushed` to its window on /push and tells how it went; sends a message of the window back as `echo:
//!   <message>`

use std::hint::black_box;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use std::{fs, thread};

use laplace_back_api::http::{Request, Response};
use laplace_back_api::{Lapp, api_path, database, front, http_client};

/// The `last_run_version` and `manifest_version` the last `init` was given.
static VERSIONS: Mutex<[Option<String>; 2]> = Mutex::new([None, None]);

/// The calls of /count of this instance.
static COUNT: AtomicU32 = AtomicU32::new(0);

/// A query that never ends by itself.
const ENDLESS_QUERY: &str = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";

struct Probe;

impl Lapp for Probe {
    fn init(last_run_version: Option<String>, manifest_version: Option<String>) -> Result<(), String> {
        if last_run_version.as_deref() == Some("fail") {
            return Err("init is told to fail".into());
        }
        // A start that takes a while: `sleep-<ms>`.
        if let Some(ms) = last_run_version
            .as_deref()
            .and_then(|version| version.strip_prefix("sleep-")?.parse().ok())
        {
            eprintln!("init sleeps for {ms} ms");
            thread::sleep(Duration::from_millis(ms));
        }
        *VERSIONS.lock().unwrap() = [last_run_version, manifest_version];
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
        // The bodies that are bytes, not texts.
        match api_path(request.uri().path()) {
            Some("/echo") => return Response::new(request.into_body()),
            Some("/bytes") => {
                let len: usize = request
                    .uri()
                    .query()
                    .and_then(|query| query.strip_prefix("n=")?.parse().ok())
                    .unwrap_or(0);
                return Response::new((0..len).map(|index| (index % 251) as u8).collect());
            },
            _ => {},
        }

        let body = match api_path(request.uri().path()) {
            Some("/loop") =>
            {
                #[allow(clippy::empty_loop)]
                loop {}
            },
            Some("/sleep") => {
                let ms = request
                    .uri()
                    .query()
                    .and_then(|query| query.strip_prefix("ms=")?.parse().ok())
                    .unwrap_or(0);
                thread::sleep(Duration::from_millis(ms));
                "slept".into()
            },
            Some("/query") => match database::query_row(ENDLESS_QUERY, &[]) {
                Ok(_) => "ok".into(),
                Err(err) => format!("error: {}", err.message()),
            },
            Some("/compute") => {
                let steps: u64 = request
                    .uri()
                    .query()
                    .and_then(|query| query.strip_prefix("n=")?.parse().ok())
                    .unwrap_or(0);
                let mut value = 0u64;
                for step in 0..steps {
                    value = black_box(value.wrapping_mul(31).wrapping_add(step));
                }
                value.to_string()
            },
            Some("/size") => request.body().len().to_string(),
            Some("/count") => (COUNT.fetch_add(1, Ordering::Relaxed) + 1).to_string(),
            Some("/alloc") => {
                let memory = vec![1u8; 1 << 30];
                black_box(&memory);
                "ok".into()
            },
            Some("/versions") => VERSIONS
                .lock()
                .unwrap()
                .each_ref()
                .map(|version| version.as_deref().unwrap_or("none"))
                .join(" "),
            Some("/print") => {
                println!("probe stdout line");
                eprint!("probe stderr ");
                eprintln!("line");
                // Unbuffered, unlike stdout: the host gets the tail without a line break.
                eprint!("probe stderr tail");
                "ok".into()
            },
            Some("/panic") => panic!("probe is told to panic"),
            Some(path) if path.starts_with("/write/") => {
                let file = &path["/write".len()..];
                match fs::write(file, "written by probe") {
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

laplace_back_api::export!(Probe);
