use zed_extension_api::{self as zed, serde_json, settings::LspSettings, LanguageServerId, Result};

const BINARY: &str = "html-live-server";
const RELEASES: &str = "https://github.com/Owhab/zed-live-server/releases/download";

struct HtmlLiveServer;

/// Fetch the server built for this extension version, unless it is already here.
///
/// The URL is fixed by version, so no rate-limited GitHub API call is needed.
fn download(id: &LanguageServerId) -> Result<String> {
    let (os, arch) = zed::current_platform();
    let arch = match arch {
        zed::Architecture::X8664 => "x86_64",
        zed::Architecture::Aarch64 => "aarch64",
        zed::Architecture::X86 => {
            return Err(format!("no prebuilt `{BINARY}` for 32-bit systems"))
        }
    };
    let (system, archive, file_type, suffix) = match os {
        zed::Os::Linux => ("unknown-linux-musl", "tar.gz", zed::DownloadedFileType::GzipTar, ""),
        zed::Os::Mac => ("apple-darwin", "tar.gz", zed::DownloadedFileType::GzipTar, ""),
        zed::Os::Windows => ("pc-windows-msvc", "zip", zed::DownloadedFileType::Zip, ".exe"),
    };
    let version = env!("CARGO_PKG_VERSION");
    let directory = format!("{BINARY}-{version}");
    let path = format!("{directory}/{BINARY}{suffix}");

    if !std::fs::metadata(&path).is_ok_and(|file| file.is_file()) {
        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::Downloading,
        );
        zed::download_file(
            &format!("{RELEASES}/v{version}/{BINARY}-{arch}-{system}.{archive}"),
            &directory,
            file_type,
        )
        .map_err(|e| format!("cannot download `{BINARY}`: {e}"))?;
        if !matches!(os, zed::Os::Windows) {
            zed::make_file_executable(&path)?;
        }
    }
    Ok(path)
}

impl zed::Extension for HtmlLiveServer {
    fn new() -> Self {
        HtmlLiveServer
    }

    fn language_server_command(
        &mut self,
        id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let configured = LspSettings::for_worktree(id.as_ref(), worktree)
            .ok()
            .and_then(|settings| settings.binary)
            .and_then(|binary| binary.path);

        let command = match configured.or_else(|| worktree.which(BINARY)) {
            Some(command) => command,
            None => download(id)?,
        };

        Ok(zed::Command {
            command,
            args: Vec::new(),
            env: Vec::new(),
        })
    }

    fn language_server_initialization_options(
        &mut self,
        id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<Option<serde_json::Value>> {
        Ok(LspSettings::for_worktree(id.as_ref(), worktree)?.initialization_options)
    }
}

zed::register_extension!(HtmlLiveServer);
