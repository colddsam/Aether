//! Plays web games in Chromium, through Playwright. The browser runs on this computer with its
//! own graphics card, and has no window.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aether_build::Tools;
use aether_platform::process::Process;
use aether_setup::{Part, PartId};
use async_trait::async_trait;

use crate::runner::{TempFolder, next_line};
use crate::{DeviceProfile, Output, Test, VmError, VmRunner, setup};

const SCRIPT: &str = include_str!("browser.mjs");

/// What plays web games, in the versions that were tested together.
struct Browser {
    node: PathBuf,
    /// The folder with Playwright's package.
    playwright: PathBuf,
    chromium: PathBuf,
}

pub struct PlaywrightWebRunner {
    browser: Option<Browser>,
}

impl PlaywrightWebRunner {
    pub fn find() -> Self {
        let find = || {
            let store = setup::store(&Tools::find())?;
            let parts = Part::browser()?;
            if !parts.iter().all(|p| store.has(p)) {
                return None;
            }
            let path = |id: PartId| parts.iter().find(|p| p.id == id).map(|p| store.path(p));
            let (node, chromium) = if cfg!(windows) {
                ("node.exe", "chrome.exe")
            } else if cfg!(target_os = "macos") {
                const APP: &str = "Google Chrome for Testing.app/Contents/MacOS/\
                                   Google Chrome for Testing";
                ("bin/node", APP)
            } else {
                ("bin/node", "chrome")
            };
            Some(Browser {
                node: path(PartId::Node)?.join(node),
                playwright: path(PartId::Playwright)?,
                chromium: path(PartId::Chromium)?.join(chromium),
            })
        };
        Self { browser: find() }
    }
}

#[async_trait]
impl VmRunner for PlaywrightWebRunner {
    fn problem(&self, _: &DeviceProfile) -> Option<String> {
        self.browser.is_none().then(|| "The browser is not set up yet".to_owned())
    }

    fn start_limit(&self) -> Duration {
        Duration::from_secs(60)
    }

    async fn run(&self, test: &Test, output: &Output<'_>) -> Result<(), VmError> {
        let Some(Browser { node, playwright, chromium }) = &self.browser else {
            return Err(VmError::Unavailable("The browser is not set up yet".to_owned()));
        };
        let profile = &test.profile;
        output.note("The browser uses the processor and graphics card of this computer");
        output.note("Memory is what the game uses, without the browser itself");
        if profile.cpu_slowdown > 1 {
            output.note(format!(
                "The browser slows down its main thread {} times, but not its graphics",
                profile.cpu_slowdown
            ));
        }
        let folder = TempFolder::new()?;
        let failed = VmError::failed;
        let script = folder.0.join("browser.mjs");
        std::fs::write(&script, SCRIPT).map_err(failed("The script cannot be written"))?;
        let server =
            Server::start(&test.game.folder).map_err(failed("The web server cannot be started"))?;
        let settings = serde_json::json!({
            "browser": chromium,
            "url": format!("http://{}/?soak-test={}", server.address, test.seconds),
            "size": profile.resolution,
            "seconds": test.seconds,
            "slowdown": profile.cpu_slowdown,
            // Phones have no second, faster card.
            "fast_gpu": profile.cpu_slowdown == 1,
            "screenshot": folder.0.join("screenshot.png"),
        });
        output.status("Starting Chromium");
        let mut command = Command::new(node);
        command.arg(&script).arg(playwright).arg(settings.to_string());
        let mut process =
            Process::start(&mut command).map_err(failed("Node.js cannot be started"))?;
        while let Some((_, line)) = next_line(&mut process).await {
            match line.split_once(' ').unwrap_or((&line, "")) {
                ("LOG", text) => output.line(text),
                ("ERROR", text) => {
                    output.line(text);
                    output.error(text);
                }
                ("NOTE", text) => output.note(text),
                ("SHOT", path) => output
                    .screenshot(std::fs::read(path).map_err(failed("The screenshot is missing"))?),
                ("DONE", _) => return Ok(()),
                ("FAIL", reason) => return Err(VmError::Failed(reason.to_owned())),
                _ => output.line(&line),
            }
        }
        Err(VmError::Failed("The browser ended unexpectedly".to_owned()))
    }
}

/// Serves the files of a game to this computer alone.
struct Server {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Server {
    fn start(folder: &Path) -> std::io::Result<Self> {
        // Only these files can be asked for, so no request leads out of the folder.
        let mut files = HashMap::new();
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            files.insert(format!("/{}", entry.file_name().to_string_lossy()), entry.path());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let files = Arc::new(files);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let files = files.clone();
                // A browser that hangs up is not a problem of the server.
                std::thread::spawn(move || drop(answer(stream, &files)));
            }
        });
        Ok(Self { address, stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread, which waits for connections.
        let _ = TcpStream::connect(self.address);
    }
}

fn answer(mut stream: TcpStream, files: &HashMap<String, PathBuf>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut request = String::new();
    // Longer requests are not for a game.
    let mut reader = BufReader::new((&stream).take(16 << 10));
    reader.read_line(&mut request)?;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        header.clear();
    }
    let mut words = request.split(' ');
    let (method, path) = (words.next(), words.next().unwrap_or_default());
    let path = path.split('?').next().unwrap_or_default();
    let path = if path == "/" { "/index.html" } else { path };
    let file = files.get(path).filter(|_| method == Some("GET"));
    let (status, kind, content) = match file {
        Some(file) => ("200 OK", kind(file), std::fs::read(file)?),
        None => ("404 Not Found", "text/plain", b"Not found".to_vec()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        content.len()
    )?;
    stream.write_all(&content)
}

fn kind(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a browser: `AETHER_CHROMIUM` names its program, and `AETHER_PLAYWRIGHT` the folder
    /// of Playwright's package.
    #[test]
    fn errors_while_a_game_ends_count() {
        let find = |name| std::env::var_os(name).map(PathBuf::from);
        let (Some(browser), Some(playwright)) =
            (find("AETHER_CHROMIUM"), find("AETHER_PLAYWRIGHT"))
        else {
            eprintln!("SKIPPED: AETHER_CHROMIUM and AETHER_PLAYWRIGHT name no browser");
            return;
        };
        // What a game does with sound, once without and once with a look at the promise.
        let errors = |handled: &str| {
            let folder = TempFolder::new().unwrap();
            let page = format!(
                "<canvas id=game></canvas><script>const sound = new AudioContext();\
                 sound.resume(){handled}; setTimeout(() => {{ console.log('\"summary\"');\
                 sound.close(); }}, 300)</script>"
            );
            std::fs::write(folder.0.join("index.html"), page).unwrap();
            let script = folder.0.join("browser.mjs");
            std::fs::write(&script, SCRIPT).unwrap();
            let server = Server::start(&folder.0).unwrap();
            let settings = serde_json::json!({
                "browser": browser,
                "url": format!("http://{}/?soak-test=1", server.address),
                "size": [320, 200],
                "slowdown": 1,
                "fast_gpu": false,
                "screenshot": folder.0.join("screenshot.png"),
            });
            let mut node = Command::new("node");
            node.arg(&script).arg(&playwright).arg(settings.to_string());
            let output = node.output().unwrap();
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(text.contains("DONE"), "{text}");
            // Browsers ask for an icon, which the page does not have.
            let is_error = |l: &&str| l.starts_with("ERROR") && !l.contains("404");
            text.lines().filter(is_error).map(str::to_owned).collect::<Vec<_>>()
        };
        let (ignored, handled) = (errors(""), errors(".catch(() => {})"));
        assert!(ignored.len() == 1 && ignored[0].contains("Without a click"), "{ignored:?}");
        assert!(handled.is_empty(), "{handled:?}");
    }

    #[test]
    fn only_the_game_is_served() {
        let folder = TempFolder::new().unwrap();
        std::fs::write(folder.0.join("index.html"), "<p>game").unwrap();
        std::fs::write(folder.0.join("player_bg.wasm"), "code").unwrap();
        let server = Server::start(&folder.0).unwrap();
        let ask = |request: &str| {
            let mut stream = TcpStream::connect(server.address).unwrap();
            write!(stream, "{request} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let page = ask("GET /?soak-test=5");
        assert!(page.starts_with("HTTP/1.1 200") && page.ends_with("<p>game"), "{page}");
        for header in ["Opener-Policy: same-origin", "Embedder-Policy: require-corp"] {
            assert!(page.contains(header), "{page}");
        }
        assert!(ask("GET /player_bg.wasm").contains("application/wasm"));
        for request in ["GET /../Cargo.toml", "GET /missing", "POST /index.html", ""] {
            assert!(ask(request).starts_with("HTTP/1.1 404"), "{request}");
        }
    }
}
