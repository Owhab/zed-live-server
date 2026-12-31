//! Language server that offers the Open Action and owns the Live Server.

mod web;

use std::{error::Error, path::PathBuf};

use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::{
    CodeAction, CodeActionParams, CodeActionProviderCapability, Command, ExecuteCommandOptions,
    ExecuteCommandParams, InitializeParams, MessageType, ServerCapabilities, ShowMessageParams,
    Url,
};
use serde::Deserialize;
use web::LiveServer;

const OPEN: &str = "html-live-server.open";
const STOP: &str = "html-live-server.stop";

#[derive(Deserialize)]
#[serde(default)]
struct Options {
    port: u16,
    network: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            port: 5500,
            network: false,
        }
    }
}

struct State {
    root: Option<PathBuf>,
    options: Options,
    live: Option<LiveServer>,
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let (connection, io_threads) = Connection::stdio();

    let capabilities = ServerCapabilities {
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        execute_command_provider: Some(ExecuteCommandOptions {
            commands: vec![OPEN.into(), STOP.into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let params: InitializeParams =
        serde_json::from_value(connection.initialize(serde_json::to_value(capabilities)?)?)?;

    #[allow(deprecated)]
    let root = params
        .workspace_folders
        .and_then(|folders| folders.into_iter().next())
        .map(|folder| folder.uri)
        .or(params.root_uri)
        .and_then(|uri| uri.to_file_path().ok());
    let mut options = Options::default();
    if let Some(value) = params.initialization_options {
        match serde_json::from_value(value) {
            Ok(parsed) => options = parsed,
            Err(e) => show(&connection, MessageType::WARNING, format!("Ignoring invalid settings: {e}"))?,
        }
    }
    let mut state = State {
        root,
        options,
        live: None,
    };

    for message in &connection.receiver {
        let Message::Request(request) = message else {
            continue;
        };
        if connection.handle_shutdown(&request)? {
            break;
        }
        handle(&connection, &mut state, request)?;
    }

    drop(state);
    drop(connection);
    io_threads.join()?;
    Ok(())
}

fn handle(
    connection: &Connection,
    state: &mut State,
    request: Request,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let id = request.id.clone();
    let response = match request.method.as_str() {
        "textDocument/codeAction" => {
            let params: CodeActionParams = serde_json::from_value(request.params)?;
            Response::new_ok(id, code_actions(state, &params.text_document.uri))
        }
        "workspace/executeCommand" => {
            let params: ExecuteCommandParams = serde_json::from_value(request.params)?;
            if let Err(error) = execute(connection, state, params) {
                show(connection, MessageType::ERROR, error)?;
            }
            Response::new_ok(id, serde_json::Value::Null)
        }
        method => Response::new_err(
            id,
            lsp_server::ErrorCode::MethodNotFound as i32,
            format!("unsupported method {method}"),
        ),
    };
    connection.sender.send(response.into())?;
    Ok(())
}

fn code_actions(state: &State, uri: &Url) -> Vec<CodeAction> {
    let is_html = uri.to_file_path().is_ok_and(|path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
    });
    let action = |title: &str, command: &str| CodeAction {
        title: title.into(),
        command: Some(Command {
            title: title.into(),
            command: command.into(),
            arguments: Some(vec![uri.as_str().into()]),
        }),
        ..Default::default()
    };
    let mut actions = Vec::new();
    if is_html {
        actions.push(action("Open with Live Server", OPEN));
    }
    if state.live.is_some() {
        actions.push(action("Stop Live Server", STOP));
    }
    actions
}

fn execute(
    connection: &Connection,
    state: &mut State,
    params: ExecuteCommandParams,
) -> Result<(), String> {
    let notify = |text: String| show(connection, MessageType::INFO, text).map_err(|e| e.to_string());
    match params.command.as_str() {
        STOP => {
            if state.live.take().is_some() {
                notify("Live Server stopped".into())?;
            }
            Ok(())
        }
        OPEN => {
            let file = params
                .arguments
                .first()
                .and_then(|a| a.as_str())
                .and_then(|a| Url::parse(a).ok())
                .and_then(|u| u.to_file_path().ok())
                .ok_or("Open with Live Server needs a saved file")?;
            if state.live.is_none() {
                // A file opened without a project is served from its own folder.
                let root = state
                    .root
                    .as_deref()
                    .filter(|root| root.is_dir())
                    .or_else(|| file.parent())
                    .ok_or("no folder to serve")?;
                let live = LiveServer::start(root, state.options.port, state.options.network)?;
                let mut text = format!("Live Server running on port {}", live.port);
                if let Some(url) = live.network_url() {
                    text = format!("{text}, network address {url}");
                }
                notify(text)?;
                state.live = Some(live);
            }
            let live = state.live.as_ref().ok_or("Live Server is not running")?;
            let url = live.url_for(&file).ok_or_else(|| {
                format!("{} is outside {}", file.display(), live.root.display())
            })?;
            // Shown in Zed's server logs, for when the browser does not appear.
            eprintln!("opening {url}");
            if std::env::var_os("HTML_LIVE_SERVER_NO_BROWSER").is_some() {
                return Ok(());
            }
            open::that_detached(&url).map_err(|e| format!("cannot open browser for {url}: {e}"))
        }
        other => Err(format!("unknown command {other}")),
    }
}

fn show(
    connection: &Connection,
    typ: MessageType,
    message: String,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let notification = Notification::new(
        "window/showMessage".into(),
        ShowMessageParams { typ, message },
    );
    connection.sender.send(notification.into())?;
    Ok(())
}
