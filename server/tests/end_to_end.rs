//! Drives the real binary the way Zed does, then talks to the Live Server.

#![cfg(unix)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread::sleep,
    time::Duration,
};

use serde_json::{json, Value};

struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Client {
    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(self.output.read_line(&mut line).unwrap() > 0, "server exited");
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.strip_prefix("Content-Length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Returns the response and any notifications that came before it.
    fn request(&mut self, id: u32, method: &str, params: Value) -> (Value, Vec<Value>) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut notes = Vec::new();
        loop {
            let message = self.read();
            if message["id"] == id {
                return (message, notes);
            }
            notes.push(message);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get(port: u16, path: &str, host: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn open_serve_reload_stop() {
    let base = std::env::temp_dir().join(format!("html-live-server-test-{}", std::process::id()));
    let root = base.join("project");
    let bin = base.join("bin");
    fs::create_dir_all(root.join("sub dir")).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join("sub dir/page.html"), "<body>hello</BODY>").unwrap();
    fs::write(root.join("style.css"), "a{}").unwrap();
    fs::write(base.join("secret.txt"), "secret").unwrap();
    symlink(base.join("secret.txt"), root.join("link.txt")).unwrap();

    // A stand-in browser that records the URL it was asked to open.
    let opened: PathBuf = base.join("opened");
    let fake = bin.join("xdg-open");
    fs::write(&fake, format!("#!/bin/sh\necho \"$1\" > '{}'\n", opened.display())).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_html-live-server"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env_remove("BROWSER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut client = Client {
        input: child.stdin.take().unwrap(),
        output: BufReader::new(child.stdout.take().unwrap()),
        child,
    };

    let uri = format!("file://{}/sub%20dir/page.html", root.display());
    client.request(1, "initialize", json!({
        "capabilities": {},
        "rootUri": format!("file://{}", root.display()),
        "initializationOptions": {"port": 47300},
    }));
    client.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));

    let actions = json!({
        "textDocument": {"uri": uri},
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
        "context": {"diagnostics": []},
    });
    let (response, _) = client.request(2, "textDocument/codeAction", actions.clone());
    assert_eq!(response["result"].as_array().unwrap().len(), 1);

    let open = json!({"command": "html-live-server.open", "arguments": [uri]});
    let (_, notes) = client.request(3, "workspace/executeCommand", open);
    let text = notes[0]["params"]["message"].as_str().unwrap();
    let port: u16 = text.rsplit(' ').next().unwrap().parse().unwrap();

    sleep(Duration::from_millis(500));
    let url = fs::read_to_string(&opened).unwrap();
    assert_eq!(url.trim(), format!("http://127.0.0.1:{port}/sub%20dir/page.html"));

    let host = format!("127.0.0.1:{port}");
    let page = get(port, "/sub%20dir/page.html", &host);
    assert!(page.contains("hello<script>") && page.contains("</BODY>"), "{page}");
    assert!(get(port, "/style.css", &host).ends_with("a{}"));
    assert!(get(port, "/sub%20dir", &host).contains("location: /sub%20dir/"));
    for escape in ["/../secret.txt", "/%2e%2e/secret.txt", "/link.txt"] {
        assert!(get(port, escape, &host).starts_with("HTTP/1.1 404"), "{escape}");
    }
    assert!(get(port, "/style.css", "evil.example").starts_with("HTTP/1.1 403"));

    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let (mut socket, _) =
        tungstenite::client(format!("ws://{host}/__live_reload"), stream).unwrap();
    fs::write(root.join("style.css"), "a{color:red}").unwrap();
    assert_eq!(socket.read().unwrap().into_text().unwrap().as_str(), "css");
    fs::write(root.join("sub dir/page.html"), "<body>bye</body>").unwrap();
    assert_eq!(socket.read().unwrap().into_text().unwrap().as_str(), "reload");

    let (response, _) = client.request(4, "textDocument/codeAction", actions);
    assert_eq!(response["result"].as_array().unwrap().len(), 2);
    client.request(5, "workspace/executeCommand", json!({"command": "html-live-server.stop"}));
    sleep(Duration::from_millis(200));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());

    fs::remove_dir_all(base).unwrap();
}
