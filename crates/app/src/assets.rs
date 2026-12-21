//! The frontend assets of the windows.
//!
//! Every lapp, the launcher included, is served by a URI scheme of its own, `lapp-<name>://localhost`:
//! that gives each its own origin, and so its own web storage, on every platform — on Windows and
//! Android a custom scheme becomes `http://<scheme>.localhost`, so the scheme is the only part of the
//! URL that can tell the lapps apart. The built-in `tauri://` scheme serves nothing ([`NoAssets`]).

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use laplace_domain::lapp::name::ReservedLappName;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::utils::mime_type::MimeType;
use tauri::{Assets, Runtime, Url};

/// The URI scheme that serves the frontend of the lapp `lapp_name`.
pub fn lapp_scheme(lapp_name: &str) -> String {
    // A scheme has to start with a letter, a lapp name may start with a digit.
    format!("lapp-{lapp_name}")
}

/// The path of the start page of a lapp in its origin.
pub const START_PAGE: &str = "/index.html";

/// Where the launcher gets the icons of the lapps, in its own origin: `<prefix><name>.png`.
pub const ICONS_PATH: &str = "/.laplace/icons/";

/// An icon that is larger is not served.
pub const ICON_MAX_SIZE: u64 = 1024 * 1024;

/// The name of the lapp whose icon the URL `path` of the launcher origin asks for.
pub fn icon_lapp_name(path: &str) -> Option<&str> {
    path.strip_prefix(ICONS_PATH)?.strip_suffix(".png")
}

/// The icon file `path` of a lapp for the launcher. The file is of the author of the lapp: it goes
/// out as a PNG image whatever is in it, and the webview is told not to guess otherwise.
pub fn icon_response(path: &Path, csp: &str) -> Response<Vec<u8>> {
    let content = fs::metadata(path)
        .ok()
        .filter(|metadata| {
            let fits = metadata.len() <= ICON_MAX_SIZE;
            if !fits {
                log::warn!("Icon '{}' is larger than {ICON_MAX_SIZE} bytes", path.display());
            }
            fits
        })
        .and_then(|_| fs::read(path).ok());

    match content {
        Some(content) => Response::builder()
            .header(header::CONTENT_TYPE, "image/png")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_SECURITY_POLICY, csp)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(content)
            .expect("the response is valid"),
        None => status(StatusCode::NOT_FOUND),
    }
}

/// The URL of the start page of the lapp `lapp_name`: the origin tells the lapp, the path is within
/// its frontend.
pub fn lapp_url(lapp_name: &str) -> Url {
    Url::parse(&format!("{}://localhost/index.html", lapp_scheme(lapp_name))).expect("a lapp name makes a valid URL")
}

/// The decoded URL `path` relative to the root of a frontend, if it is made of plain components
/// only: `/dist/a.js` is `dist/a.js`, `/` and anything with `..` are none.
fn relative_path(path: &str) -> Option<&Path> {
    let relative = Path::new(path.strip_prefix('/')?);
    let mut components = relative.components().peekable();
    (components.peek().is_some() && components.all(is_component_normal)).then_some(relative)
}

/// Whether `relative` is in the shared `vendor` assets, which every lapp reaches at `/vendor/`.
fn is_vendor(relative: &Path) -> bool {
    relative.components().next() == Some(Component::Normal(ReservedLappName::VENDOR.as_ref()))
}

/// Whether the window of the lapp `lapp_name` may navigate to `url`: only within its own origin —
/// its scheme, in the custom form or the `http(s)://<scheme>.localhost` one of Windows and Android —
/// and not to the shared `vendor` assets.
pub fn is_navigation_allowed(lapp_name: &str, url: &Url) -> bool {
    let scheme = lapp_scheme(lapp_name);
    let host = url.host_str();
    let own_origin = (url.scheme() == scheme && host == Some("localhost"))
        || (matches!(url.scheme(), "http" | "https") && host == Some(&format!("{scheme}.localhost")));

    own_origin && relative_path(&decode(url.path())).is_some_and(|relative| !is_vendor(relative))
}

fn is_component_normal(component: Component) -> bool {
    matches!(component, Component::Normal(_))
}

fn decode(path: &str) -> Cow<'_, str> {
    percent_encoding::percent_decode_str(path).decode_utf8_lossy()
}

/// The frontend files in `platform.frontend_assets_root`.
pub struct FsStoredAssets {
    root: PathBuf,
}

impl FsStoredAssets {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `platform.frontend_assets_root`: the frontends of the lapps by their names.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The response of the scheme of the lapp `lapp_name` to a request of the window `webview_label`.
    ///
    /// Only the window of the lapp itself gets anything: its own frontend at the root of its origin,
    /// `<root>/<lapp_name>/<path>`, and the shared `vendor` assets at `/vendor/`, `<root>/vendor/`.
    /// Every file goes out with the `Content-Security-Policy` `csp` of the window.
    ///
    /// The launcher routes its pages by itself: its window gets its start page at `/` and at every
    /// path that is no file and has no extension — a page, not a file that is missing.
    pub fn respond(
        &self,
        lapp_name: &str,
        webview_label: &str,
        request: &Request<Vec<u8>>,
        csp: &str,
    ) -> Response<Vec<u8>> {
        let decoded_path = decode(request.uri().path());
        let is_own = webview_label == lapp_name;
        let routes_pages = is_own && ReservedLappName::check_launcher(lapp_name);
        let path = if routes_pages && decoded_path == "/" {
            START_PAGE
        } else {
            &*decoded_path
        };

        let file_path = is_own.then(|| self.file_path(lapp_name, path)).flatten();
        let Some(file_path) = file_path else {
            log::warn!("Window '{webview_label}' is denied the asset '{}'", request.uri());
            return status(StatusCode::FORBIDDEN);
        };

        let file = |content: Vec<u8>, path: &str| {
            Response::builder()
                .header(header::CONTENT_TYPE, MimeType::parse(&content, path))
                .header(header::CONTENT_SECURITY_POLICY, csp)
                // The files change with an update of the lapp: the webview asks for them anew.
                .header(header::CACHE_CONTROL, "no-cache")
                .body(content)
                .expect("the response is valid")
        };
        let is_page = routes_pages && Path::new(path).extension().is_none();
        let read = fs::read(&file_path).map(|content| (content, path)).or_else(|err| {
            match self.file_path(lapp_name, START_PAGE) {
                Some(start_page) if is_page => fs::read(start_page).map(|content| (content, START_PAGE)),
                _ => Err(err),
            }
        });

        match read {
            Ok((content, path)) => file(content, path),
            Err(err) => {
                // The webview asks for the icon of every page by itself: a lapp without one is fine.
                let level = if path == "/favicon.ico" && err.kind() == io::ErrorKind::NotFound {
                    log::Level::Debug
                } else {
                    log::Level::Warn
                };
                log::log!(
                    level,
                    "Asset '{path}' is not read from '{}': {err}",
                    file_path.display()
                );
                status(StatusCode::NOT_FOUND)
            },
        }
    }

    /// The file of the decoded URL `path` in the origin of the lapp `lapp_name`, if the path does
    /// not lead out of its frontend or of `vendor`.
    fn file_path(&self, lapp_name: &str, path: &str) -> Option<PathBuf> {
        let relative = relative_path(path)?;
        Some(if is_vendor(relative) {
            self.root.join(relative)
        } else {
            self.root.join(lapp_name).join(relative)
        })
    }
}

pub fn status(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .body(Vec::new())
        .expect("the response is valid")
}

/// The assets of the built-in `tauri://` scheme: none, since every window is on its lapp scheme.
pub struct NoAssets;

impl<R: Runtime> Assets<R> for NoAssets {
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        log::warn!("Asset '{}' is requested through the tauri scheme", key.as_ref());
        None
    }

    fn iter(&self) -> Box<AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }

    fn csp_hashes(&self, _html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laplace-assets-{}-{name}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        dir
    }

    #[test]
    fn paths_are_within_the_frontend_or_vendor() {
        let assets = FsStoredAssets::new("/front");
        let file = |path: &str| assets.file_path("echo", &decode(path));

        assert_eq!(file("/index.html"), Some(PathBuf::from("/front/echo/index.html")));
        assert_eq!(
            file("/dist/echo-front.js"),
            Some(PathBuf::from("/front/echo/dist/echo-front.js"))
        );
        assert_eq!(
            file("/vendor/htmx/2.0.8/htmx.min.js"),
            Some(PathBuf::from("/front/vendor/htmx/2.0.8/htmx.min.js"))
        );

        for path in [
            "/",
            "",
            "/..%2Fother/index.html",
            "/../other/index.html",
            "/vendor/..%2F..%2FLaplace.toml",
            "/dist%2F..%2F..%2F..%2FLaplace.toml",
        ] {
            assert_eq!(file(path), None, "{path}");
        }
    }

    #[test]
    fn lapp_window_navigates_within_its_own_origin_only() {
        let allowed = |url: &str| is_navigation_allowed("echo", &Url::parse(url).unwrap());

        assert!(allowed("lapp-echo://localhost/index.html"));
        assert!(allowed("lapp-echo://localhost/sub/page.html?x=1#y"));
        assert!(allowed("http://lapp-echo.localhost/index.html"));
        assert!(allowed("https://lapp-echo.localhost/index.html"));
        assert!(allowed(lapp_url("echo").as_str()));

        for url in [
            "lapp-echo://localhost/vendor/htmx/2.0.8/htmx.min.js",
            "lapp-echo://localhost/..%2F..%2FLaplace.toml",
            "lapp-echo://localhost/",
            "lapp-echo://other/index.html",
            "lapp-notes://localhost/index.html",
            "lapp-laplace://localhost/index.html",
            "http://lapp-notes.localhost/index.html",
            "http://localhost/index.html",
            "https://example.org/index.html",
            "tauri://localhost/index.html",
            "about:blank",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }

    #[test]
    fn lapp_url_is_on_its_own_scheme() {
        assert_eq!(lapp_url("echo").as_str(), "lapp-echo://localhost/index.html");
        assert_eq!(lapp_url("2048").scheme(), "lapp-2048");
    }

    #[test]
    fn scheme_serves_only_the_window_of_its_lapp() {
        let dir = temp_dir("not_lead_out");
        let assets_root = dir.join("front");
        fs::create_dir_all(assets_root.join("echo")).unwrap();
        fs::create_dir_all(assets_root.join("notes")).unwrap();
        fs::create_dir_all(assets_root.join("vendor")).unwrap();
        fs::write(assets_root.join("echo/index.html"), "echo").unwrap();
        fs::write(assets_root.join("notes/index.html"), "notes").unwrap();
        fs::write(assets_root.join("vendor/shared.js"), "shared").unwrap();
        fs::write(dir.join("secret.toml"), "secret").unwrap();
        let assets = FsStoredAssets::new(&assets_root);

        let get = |window: &str, uri: &str| {
            let request = Request::get(uri).body(Vec::new()).unwrap();
            assets.respond("echo", window, &request, "default-src 'none'")
        };

        let response = get("echo", "lapp-echo://localhost/index.html");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), b"echo");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "default-src 'none'"
        );
        assert_eq!(get("echo", "lapp-echo://localhost/vendor/shared.js").body(), b"shared");

        assert_eq!(
            get("notes", "lapp-echo://localhost/index.html").status(),
            StatusCode::FORBIDDEN
        );
        // Another lapp is not reachable by its old path either.
        assert_eq!(
            get("echo", "lapp-echo://localhost/notes/index.html").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get("echo", "lapp-echo://localhost/..%2Fsecret.toml").status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get("echo", "lapp-echo://localhost/missing.js").status(),
            StatusCode::NOT_FOUND
        );

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn launcher_window_gets_its_start_page_at_the_paths_of_its_pages() {
        let dir = temp_dir("pages");
        let assets_root = dir.join("front");
        for (file, content) in [
            ("laplace/index.html", "launcher"),
            ("laplace/main.js", "main()"),
            ("echo/index.html", "echo"),
        ] {
            let path = assets_root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        fs::write(dir.join("secret.toml"), "secret").unwrap();
        let assets = FsStoredAssets::new(&assets_root);

        let get = |lapp: &str, window: &str, path: &str| {
            let request = Request::get(format!("lapp-{lapp}://localhost{path}"))
                .body(Vec::new())
                .unwrap();
            assets.respond(lapp, window, &request, "default-src 'none'")
        };

        for page in [
            "/",
            "/lapps",
            "/lapps/echo",
            "/notifications",
            "/settings",
            "/no/such/page",
        ] {
            let response = get("laplace", "laplace", page);
            assert_eq!(response.status(), StatusCode::OK, "{page}");
            assert_eq!(response.body(), b"launcher", "{page}");
            assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html", "{page}");
        }
        assert_eq!(get("laplace", "laplace", "/main.js").body(), b"main()");

        // A file that is missing is not a page, and nothing leads out of the frontend.
        for missing in ["/dist/missing.js", "/missing.css", "/lapps/echo.png"] {
            assert_eq!(
                get("laplace", "laplace", missing).status(),
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }
        for outside in ["/..%2Fsecret.toml", "/lapps/..%2F..%2F..%2Fsecret.toml"] {
            assert_eq!(
                get("laplace", "laplace", outside).status(),
                StatusCode::FORBIDDEN,
                "{outside}"
            );
        }

        // Only the launcher routes pages, and only for its own window.
        for page in ["/", "/lapps"] {
            assert_ne!(get("echo", "echo", page).status(), StatusCode::OK, "{page}");
            assert_eq!(get("laplace", "echo", page).status(), StatusCode::FORBIDDEN, "{page}");
        }
        assert_eq!(get("echo", "echo", "/lapps").status(), StatusCode::NOT_FOUND);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn icon_goes_out_as_a_png_image_whatever_it_is() {
        let dir = temp_dir("icon");
        fs::create_dir_all(&dir).unwrap();
        let icon = dir.join("icon.png");
        fs::write(&icon, "<svg onload=\"alert(1)\"/>").unwrap();

        let response = icon_response(&icon, "default-src 'none'");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(response.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "default-src 'none'"
        );

        fs::write(&icon, vec![0; ICON_MAX_SIZE as usize + 1]).unwrap();
        assert_eq!(icon_response(&icon, "").status(), StatusCode::NOT_FOUND);
        assert_eq!(
            icon_response(&dir.join("missing.png"), "").status(),
            StatusCode::NOT_FOUND
        );

        assert_eq!(icon_lapp_name("/.laplace/icons/echo.png"), Some("echo"));
        for not_an_icon in ["/.laplace/icons/echo", "/icons/echo.png", "/.laplace/clean.js"] {
            assert_eq!(icon_lapp_name(not_an_icon), None, "{not_an_icon}");
        }

        fs::remove_dir_all(dir).unwrap();
    }
}
