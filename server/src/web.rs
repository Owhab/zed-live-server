//! The Live Server: static files from the Served Root, plus Reload over a WebSocket.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket},
    path::{Component, Path, PathBuf},
    sync::{mpsc, Arc},
    time::Duration,
};

use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Request, State,
    },
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use notify::{event::ModifyKind, EventKind, RecursiveMode, Watcher};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use tokio::sync::broadcast;
use tower::ServiceExt;
use tower_http::services::ServeFile;

const RELOAD_SCRIPT: &str = include_str!("reload.js");
const PORTS_TO_TRY: u16 = 100;
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

struct Shared {
    root: PathBuf,
    reload: broadcast::Sender<&'static str>,
}

/// A running Live Server. Dropping it closes the port and every connection.
pub struct LiveServer {
    pub root: PathBuf,
    pub port: u16,
    network: bool,
    _watcher: notify::RecommendedWatcher,
    _runtime: tokio::runtime::Runtime,
}

impl LiveServer {
    pub fn start(root: &Path, preferred_port: u16, network: bool) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("cannot open {}: {e}", root.display()))?;
        let listener = bind(preferred_port, network)?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();

        let (reload, _) = broadcast::channel(16);
        let watcher = watch(&root, reload.clone())?;
        let shared = Arc::new(Shared {
            root: root.clone(),
            reload,
        });

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let app = Router::new()
            .route("/__live_reload", get(upgrade))
            .fallback(serve)
            .with_state(shared);
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?
        };
        runtime.spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                eprintln!("html-live-server: {e}");
            }
        });

        Ok(Self {
            root,
            port,
            network,
            _watcher: watcher,
            _runtime: runtime,
        })
    }

    /// Browser URL for a file, or `None` if it lies outside the Served Root.
    pub fn url_for(&self, file: &Path) -> Option<String> {
        let file = file.canonicalize().ok()?;
        let relative = file.strip_prefix(&self.root).ok()?;
        let path: Vec<String> = relative
            .components()
            .map(|c| utf8_percent_encode(&c.as_os_str().to_string_lossy(), SEGMENT).to_string())
            .collect();
        Some(format!("http://127.0.0.1:{}/{}", self.port, path.join("/")))
    }

    /// Address for other devices, when network access is on.
    pub fn network_url(&self) -> Option<String> {
        if !self.network {
            return None;
        }
        // Connecting a UDP socket sends nothing; it only picks the outgoing interface.
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        Some(format!(
            "http://{}:{}/",
            socket.local_addr().ok()?.ip(),
            self.port
        ))
    }
}

fn bind(preferred: u16, network: bool) -> Result<TcpListener, String> {
    let ip = if network {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let last = preferred.saturating_add(PORTS_TO_TRY - 1);
    (preferred..=last)
        .find_map(|port| TcpListener::bind(SocketAddr::from((ip, port))).ok())
        .ok_or_else(|| format!("no free port between {preferred} and {last}"))
}

fn watch(
    root: &Path,
    reload: broadcast::Sender<&'static str>,
) -> Result<notify::RecommendedWatcher, String> {
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let watched = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        let saved = matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Name(_) | ModifyKind::Any)
        );
        if !saved {
            return;
        }
        let modified = matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any)
        );
        for path in event.paths {
            // Windows also marks a folder as modified when a file inside it is saved.
            if modified && path.is_dir() {
                continue;
            }
            let ignored = path.strip_prefix(&watched).is_ok_and(|relative| {
                relative
                    .components()
                    .any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "node_modules")))
            });
            if !ignored {
                let _ = tx.send(path);
            }
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(|e| format!("cannot watch {}: {e}", root.display()))?;

    // One save produces several events; group them into one Reload.
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut only_css = is_css(&first);
            while let Ok(next) = rx.recv_timeout(Duration::from_millis(100)) {
                only_css &= is_css(&next);
            }
            let _ = reload.send(if only_css { "css" } else { "reload" });
        }
    });
    Ok(watcher)
}

fn is_css(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("css"))
}

/// Accept only `localhost` or a literal IP as Host, which blocks DNS rebinding.
fn host_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name == "localhost" || name.parse::<IpAddr>().is_ok()
}

async fn upgrade(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
    let same_origin = origin.is_none_or(|o| o.split_once("://").map(|(_, o)| o) == host);
    if !host_allowed(&headers) || !same_origin {
        return StatusCode::FORBIDDEN.into_response();
    }
    let messages = shared.reload.subscribe();
    ws.on_upgrade(move |socket| forward(socket, messages))
}

async fn forward(mut socket: WebSocket, mut messages: broadcast::Receiver<&'static str>) {
    loop {
        tokio::select! {
            message = messages.recv() => {
                let Ok(message) = message else { break };
                if socket.send(Message::Text(message.into())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => {
                if !matches!(incoming, Some(Ok(_))) {
                    break;
                }
            }
        }
    }
}

async fn serve(State(shared): State<Arc<Shared>>, request: Request) -> Response {
    if !host_allowed(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }

    let raw = request.uri().path().to_owned();
    let decoded = percent_decode_str(&raw).decode_utf8_lossy().into_owned();
    let relative = Path::new(decoded.trim_start_matches('/'));
    // Refuse drive and UNC paths before touching the filesystem: on Windows, merely
    // resolving `\\\\host\share` would send the user's credentials to that host.
    if relative
        .components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Canonicalizing resolves `..` and symlinks before the containment check.
    let Ok(mut file) = tokio::fs::canonicalize(shared.root.join(relative)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !file.starts_with(&shared.root) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if file.is_dir() {
        if !raw.ends_with('/') {
            // A single leading slash, so the redirect cannot leave this host.
            let location = format!("/{}/", raw.trim_start_matches('/'));
            return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, location)]).into_response();
        }
        file.push("index.html");
    }

    let mime = mime_guess::from_path(&file).first_or_octet_stream();
    let mut response = if mime == mime_guess::mime::TEXT_HTML {
        match tokio::fs::read(&file).await {
            Ok(html) => (
                [(header::CONTENT_TYPE, "text/html")],
                Body::from(inject(html)),
            )
                .into_response(),
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        }
    } else {
        match ServeFile::new(&file).oneshot(request).await {
            Ok(response) => response.map(Body::new),
            Err(never) => match never {},
        }
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Put the Reload script before the last `</body>`, or at the end if there is none.
fn inject(mut html: Vec<u8>) -> Vec<u8> {
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    html.splice(at..at, RELOAD_SCRIPT.bytes());
    html
}
