//! The link to Blender, Unity and other programs: a small server for the connectors in
//! `integrations`, and what it does to the scene.
//!
//! It listens on loopback only, and only while the user wants it. Every request needs a key that
//! is new each time and that only programs of the same user can read. Pages in a browser cannot
//! use it: they cannot know the key, and requests with an `Origin` are refused anyway.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aether_core::{CommandBus, CommandSource, EntityId, LinkId, LinkSource, Scene};
use aether_interchange::link::{self, Choices, Conflict, Package, Report, Side, Wanted};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::sources::{Loaded, Sources};

/// Raised when an older add-on could not talk to this version.
pub const PROTOCOL: u32 = 1;
const KEY_HEADER: &str = "x-aether-key";
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the scene has to stay the same before the add-on hears about a change.
const QUIET: Duration = Duration::from_millis(300);
/// After this long without a question, nobody is listening.
const LISTENING: Duration = Duration::from_secs(5);

/// Most files that are followed at the same time.
const MOST_LISTENERS: usize = 16;

/// Where the add-on finds the port and the key of the running editor.
pub const ADDRESS_FILE: &str = "blender-link.json";

#[derive(Debug, Serialize, Deserialize)]
struct Address {
    protocol: u32,
    port: u16,
    key: String,
}

enum Ask {
    /// Which version of each mesh this side has, since the add-on leaves out what is known.
    Known(Box<Package>),
    Push(Box<Package>),
    Pull(Box<Package>),
    Confirm(Box<Package>),
}

type Answer = Result<Vec<u8>, (StatusCode, String)>;

struct Pending {
    ask: Ask,
    reply: oneshot::Sender<Answer>,
}

/// What the add-on asks for all the time, so it is ready without waiting for the editor.
#[derive(Default)]
struct News {
    /// By the ID of the file that they ask about.
    listeners: BTreeMap<String, Listening>,
    is_busy: bool,
}

/// A program that has a file open and wants to know about changes.
struct Listening {
    app: String,
    /// When it asked last.
    asked: Instant,
    /// Number of the scene's state in which the changes were counted.
    counted: Option<u64>,
    changes: usize,
}

struct Shared {
    key: String,
    port: u16,
    sender: Sender<Pending>,
    wake: Arc<dyn Fn() + Send + Sync>,
    news: Mutex<News>,
}

impl Shared {
    fn news(&self) -> MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Server {
    shared: Arc<Shared>,
    queue: Receiver<Pending>,
    runtime: Option<tokio::runtime::Runtime>,
    file: Option<PathBuf>,
}

/// All links of the open scene: the server for the add-on, linked files, and what waits for a
/// decision. Lives on the main thread.
pub struct BlenderLink {
    folder: Option<PathBuf>,
    wake: Arc<dyn Fn() + Send + Sync>,
    server: Option<Server>,
    pub(crate) sources: Sources,
    /// Why the last file could not be read.
    error: Option<String>,
    /// What both sides changed, with the content that waits for a decision.
    waiting: Vec<(Conflict, Arc<Package>)>,
    last: Option<Report>,
    /// Edits of the scene, and since when it has the present ones.
    seen: (u64, Instant),
}

fn new_key() -> std::io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Server {
    /// Writes the address into `folder`.
    fn start(
        folder: Option<&Path>,
        port: u16,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("aether-blender")
            .enable_all()
            .build()?;
        let bind =
            |port| runtime.block_on(tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)));
        let listener = bind(port).or_else(|_| bind(0))?;
        let port = listener.local_addr()?.port();
        let (sender, queue) = channel();
        let shared =
            Arc::new(Shared { key: new_key()?, port, sender, wake, news: Mutex::default() });
        let file = folder.map(|f| f.join(ADDRESS_FILE));
        if let Some(file) = &file {
            let address = Address { protocol: PROTOCOL, port, key: shared.key.clone() };
            aether_platform::write_private(file, &serde_json::to_vec(&address)?)?;
        }
        let routes = axum::Router::new()
            .route("/news", get(news))
            .route("/known", post(known))
            .route("/push", post(push))
            .route("/pull", post(pull))
            .route("/confirm", post(confirm));
        // The add-on for Blender has its own way in from before there were other programs.
        let router = axum::Router::new()
            .nest("/blender/v1", routes.clone().route("/hello", get(hello_blender)))
            .nest("/link/v1", routes.route("/hello", get(hello)))
            .layer(DefaultBodyLimit::max(link::MAX_BYTES))
            // Outermost, so that nothing is read from strangers.
            .layer(middleware::from_fn_with_state(shared.clone(), guard))
            .with_state(shared.clone());
        runtime.spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                log::error!("the link to other programs stopped: {error}");
            }
        });
        Ok(Self { shared, queue, runtime: Some(runtime), file })
    }
}

impl BlenderLink {
    pub const DEFAULT_PORT: u16 = 7879;

    /// Settings and the address of the server are kept in `folder`.
    pub fn new(folder: Option<&Path>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        Self {
            folder: folder.map(Path::to_owned),
            sources: Sources::new(folder, wake.clone()),
            wake,
            server: None,
            error: None,
            waiting: Vec::new(),
            last: None,
            seen: (0, Instant::now()),
        }
    }

    /// Lets the add-on connect on `port`, or on any free one if that is taken.
    pub fn start(&mut self, port: u16) -> std::io::Result<()> {
        self.server = None;
        self.server = Some(Server::start(self.folder.as_deref(), port, self.wake.clone())?);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.server = None;
    }

    pub fn port(&self) -> Option<u16> {
        self.server.as_ref().map(|s| s.shared.port)
    }

    /// For tests, which do not read the file.
    pub fn key(&self) -> Option<&str> {
        self.server.as_ref().map(|s| s.shared.key.as_str())
    }

    /// The files that somebody has open, with the names of the programs.
    fn listening(&self) -> Vec<(String, String)> {
        let Some(server) = &self.server else { return Vec::new() };
        let news = server.shared.news();
        let now = news.listeners.iter().filter(|(_, l)| l.asked.elapsed() < LISTENING);
        now.map(|(file, l)| (file.clone(), l.app.clone())).collect()
    }

    /// The programs that listen at the moment, such as "Blender 5.3.1 and Unity 6000.3".
    pub fn listener(&self) -> Option<String> {
        let mut apps: Vec<String> = self.listening().into_iter().map(|(_, app)| app).collect();
        apps.sort();
        apps.dedup();
        (!apps.is_empty()).then(|| apps.join(" and "))
    }

    /// Why the last file could not be read.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Begins to read a linked file again.
    pub fn reload(
        &mut self,
        scene: &Scene,
        id: LinkId,
        scene_file: Option<&Path>,
    ) -> Result<(), String> {
        self.error = None;
        self.sources.reload(scene, id, scene_file)
    }

    /// Begins to read a file and link it.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        self.error = None;
        self.sources.open(path)
    }

    /// Chooses the program that reads files of Blender. Only the user may do that.
    pub fn set_program(&mut self, program: &Path) -> Result<(), String> {
        self.sources.set_program(program)
    }

    pub fn sources(&self) -> &Sources {
        &self.sources
    }

    pub fn last(&self) -> Option<&Report> {
        self.last.as_ref()
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &Conflict> {
        self.waiting.iter().map(|(c, _)| c)
    }

    /// Forgets what belongs to a scene that was closed.
    pub fn forget(&mut self) {
        self.waiting.clear();
        self.last = None;
        if let Some(server) = &self.server {
            server.shared.news().listeners.values_mut().for_each(|l| l.counted = None);
        }
        self.error = None;
        self.sources.forget();
    }

    /// Answers what came in. While `is_busy`, for example during play, changes have to wait.
    /// Returns messages for the user, and whether to call it again soon.
    pub fn update(
        &mut self,
        bus: &mut CommandBus,
        scene_file: Option<&Path>,
        selection: Option<EntityId>,
        is_busy: bool,
    ) -> (Vec<(String, bool)>, bool) {
        let mut messages = Vec::new();
        while let Some(Pending { ask, reply }) =
            self.server.as_ref().and_then(|s| s.queue.try_recv().ok())
        {
            let answer = if is_busy || bus.is_playing() {
                let text = "Aether is busy. Stop the game or finish the edit first.";
                Err((StatusCode::SERVICE_UNAVAILABLE, text.to_owned()))
            } else {
                self.answer(bus, ask, scene_file, selection, &mut messages)
            };
            if let Err((_, text)) = &answer {
                messages.push((format!("Link: {text}"), true));
            }
            // The add-on may have stopped waiting.
            let _ = reply.send(answer);
        }
        // Other programs hand over the files that they have open themselves.
        let open: Vec<String> = self.listening().into_iter().map(|(file, _)| file).collect();
        self.sources.update(bus, scene_file, &open);
        if !(is_busy || bus.is_playing())
            && let Some(loaded) = self.sources.finished()
        {
            let name = loaded.name.clone();
            match self.reloaded(bus, loaded, scene_file) {
                Ok(report) => messages.extend(messages_of(&name, &report)),
                Err(error) => {
                    let text = format!("Could not read {name}: {error}");
                    self.error = Some(text.clone());
                    messages.push((text, true));
                }
            }
        }
        let is_waiting = self.count(bus, is_busy || bus.is_playing());
        (messages, is_waiting)
    }

    /// Counts what the add-on should fetch, once the scene is quiet.
    fn count(&mut self, bus: &CommandBus, is_busy: bool) -> bool {
        let Some(server) = &self.server else { return false };
        let mut news = server.shared.news();
        news.is_busy = is_busy;
        if is_busy {
            return false;
        }
        if self.seen.0 != bus.edits() {
            self.seen = (bus.edits(), Instant::now());
        }
        let is_old =
            |l: &Listening| l.asked.elapsed() <= LISTENING && l.counted != Some(bus.edits());
        for (file, listening) in news.listeners.iter_mut().filter(|(_, l)| is_old(l)) {
            if self.seen.1.elapsed() < QUIET {
                return true;
            }
            listening.counted = Some(bus.edits());
            let scene = bus.scene();
            let known = link::link_of(scene, file).and_then(|id| scene.link(id));
            listening.changes = known.map_or(0, |l| link::count_changes(scene, &l.link));
        }
        false
    }

    fn answer(
        &mut self,
        bus: &mut CommandBus,
        ask: Ask,
        scene_file: Option<&Path>,
        selection: Option<EntityId>,
        messages: &mut Vec<(String, bool)>,
    ) -> Answer {
        let failed = |e: &dyn std::fmt::Display| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string());
        match ask {
            Ask::Known(package) => {
                let scene = bus.scene();
                let link = link::link_of(scene, &package.file.id).and_then(|id| scene.link(id));
                let items = link.iter().flat_map(|l| &l.link.items);
                let meshes: BTreeMap<&str, &str> = items
                    .filter(|(_, i)| i.parts.iter().all(|p| scene.contains(p.entity)))
                    .filter_map(|(id, i)| {
                        Some((id.as_str(), i.agreed.get("mesh")?.theirs.as_str()))
                    })
                    .collect();
                serde_json::to_vec(&meshes).map_err(|e| failed(&e))
            }
            Ask::Push(package) => {
                let choices = package.choices.clone();
                let app = app_name(&package).to_owned();
                let report = self
                    .receive(bus, Arc::from(package), &choices, scene_file, None)
                    .map_err(|e| failed(&e))?;
                messages.extend(describe(&app, &report).map(|m| (m, false)));
                serde_json::to_vec(&report).map_err(|e| failed(&e))
            }
            Ask::Pull(package) => {
                let wanted = match package.wanted {
                    link::Request::Shared => Wanted::Shared,
                    link::Request::All => Wanted::All,
                    link::Request::Selection => Wanted::Below(selection.into_iter().collect()),
                };
                let mut sent =
                    link::send(bus.scene(), &package, &wanted).map_err(|e| failed(&e))?;
                // What cannot go over is to be decided in this program, too.
                let state: Arc<Package> = Arc::from(package);
                self.waiting.retain(|(c, p)| p.file.id != state.file.id || !has(&state, &c.id));
                let new = sent.conflicts.iter();
                self.waiting.extend(new.map(|c| (c.clone(), state.clone())));
                sent.package.render_sounds(&aether_audio::render);
                let package = sent.package.to_bytes().map_err(|e| failed(&e))?;
                let conflicts = serde_json::to_vec(&sent.conflicts).map_err(|e| failed(&e))?;
                // Two JSON values, so that the large one is not copied.
                Ok([b"{\"conflicts\":", &*conflicts, b",\"package\":", &*package, b"}"].concat())
            }
            Ask::Confirm(package) => {
                let source = source_of(bus, &package, scene_file, None);
                let command =
                    link::confirm(bus.scene(), &package, source).map_err(|e| failed(&e))?;
                if let Some(command) = command {
                    bus.dispatch(CommandSource::Agent, command).map_err(|e| failed(&e))?;
                }
                Ok(b"{}".to_vec())
            }
        }
    }

    fn reloaded(
        &mut self,
        bus: &mut CommandBus,
        loaded: Loaded,
        scene_file: Option<&Path>,
    ) -> Result<Report, String> {
        let (package, sum) = loaded.result?;
        if loaded.link.is_some_and(|id| bus.scene().link(id).is_none()) {
            return Err("its link is gone".to_owned());
        }
        if loaded.file.is_some_and(|file| file != package.file.id) {
            return Err("it is another file than the one that was linked".to_owned());
        }
        self.receive(bus, package, &Choices::new(), scene_file, Some(sum))
    }

    /// Takes over a package, whether it came through the server or from a file. `sum` is the
    /// checksum of the file that it was read from.
    pub fn receive(
        &mut self,
        bus: &mut CommandBus,
        package: Arc<Package>,
        choices: &Choices,
        scene_file: Option<&Path>,
        sum: Option<String>,
    ) -> Result<Report, String> {
        let source = source_of(bus, &package, scene_file, sum);
        let received = link::receive(bus.scene(), &package, source, choices);
        let received = received.map_err(|e| e.to_string())?;
        if let Some(command) = received.command {
            bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())?;
        }
        self.waiting.retain(|(c, p)| p.file.id != package.file.id || !has(&package, &c.id));
        let new = received.report.conflicts.iter();
        self.waiting.extend(new.map(|c| (c.clone(), package.clone())));
        self.last = Some(received.report.clone());
        Ok(received.report)
    }

    /// Decides about one thing that both sides changed, or about all.
    pub fn resolve(
        &mut self,
        bus: &mut CommandBus,
        id: Option<&str>,
        side: Side,
        scene_file: Option<&Path>,
    ) -> Result<(), String> {
        if bus.is_playing() {
            return Err("stop the game first".to_owned());
        }
        let is_it = |c: &Conflict| id.is_none_or(|id| c.id == id);
        let mut chosen: Vec<(String, Arc<Package>)> = Vec::new();
        for (conflict, package) in self.waiting.iter().filter(|(c, _)| is_it(c)) {
            // Two programs may have got the same new thing from here, with the same ID.
            let is_same = |(id, p): &(String, Arc<Package>)| {
                *id == conflict.id && p.file.id == package.file.id
            };
            if !chosen.iter().any(is_same) {
                chosen.push((conflict.id.clone(), package.clone()));
            }
        }
        if chosen.is_empty() {
            return Err("there is nothing to decide about".to_owned());
        }
        for (id, package) in chosen {
            // The rest of the package may be out of date by now.
            let one = Arc::new(package.only(&id));
            self.receive(bus, one, &[(id, side)].into(), scene_file, None)?;
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
        // Another editor may have written its own address since.
        if let Some(file) = &self.file {
            let own = std::fs::read(file)
                .ok()
                .and_then(|data| serde_json::from_slice::<Address>(&data).ok())
                .is_some_and(|a| a.key == self.shared.key);
            if own {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// What to tell the user about a file that was read, and whether it is an error.
pub fn messages_of(name: &str, report: &Report) -> Vec<(String, bool)> {
    let (added, changed, removed) = (report.added, report.changed, report.removed);
    let mut out =
        vec![(format!("{name}: {added} added, {changed} changed, {removed} removed"), false)];
    out.extend(report.warnings.iter().map(|w| (format!("{name}: {w}"), false)));
    if !report.conflicts.is_empty() {
        let count = report.conflicts.len();
        out.push((format!("{name}: {count} changes wait, because both sides made them"), true));
    }
    out
}

/// The program that a package comes from, without its version.
pub fn app_name(package: &Package) -> &str {
    match package.app.split(' ').next() {
        None | Some("") => "another program",
        Some(name) => name,
    }
}

/// One line about an exchange that did something.
fn describe(app: &str, report: &Report) -> Option<String> {
    let parts = [
        (report.added, "added"),
        (report.changed, "changed"),
        (report.removed, "removed"),
        (report.conflicts.len(), "changed on both sides"),
    ];
    let parts: Vec<String> =
        parts.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}")).collect();
    (!parts.is_empty()).then(|| format!("From {app}: {}", parts.join(", ")))
}

/// Whether a package says something about a thing.
fn has(package: &Package, id: &str) -> bool {
    package.objects.iter().any(|o| o.id == id)
        || package.materials.iter().any(|m| m.id == id)
        || package.collections.iter().any(|c| c.id == id)
        || package.rigs.iter().any(|r| r.id == id)
}

/// Where the file of a package is, relative to the scene if it is below its folder.
fn source_of(
    bus: &CommandBus,
    package: &Package,
    scene_file: Option<&Path>,
    sum: Option<String>,
) -> Option<LinkSource> {
    let path = &package.file.path;
    if path.is_empty() {
        return None;
    }
    let below =
        scene_file.and_then(Path::parent).and_then(|f| Path::new(path).strip_prefix(f).ok());
    let path = below.map_or_else(|| path.clone(), |p| p.to_string_lossy().into_owned());
    let path = path.replace('\\', "/");
    let known = link::link_of(bus.scene(), &package.file.id).and_then(|id| bus.scene().link(id));
    let known = known.and_then(|l| l.link.source.clone()).unwrap_or_default();
    Some(LinkSource { path, hash: sum.unwrap_or(known.hash), ..known })
}

fn refuse(status: StatusCode, text: impl Into<String>) -> Response {
    let body = serde_json::json!({ "error": text.into() }).to_string();
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// Compares all bytes, so that the time says nothing about where a wrong key differs.
fn is_equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn is_own_host(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else { return false };
    let own = SocketAddr::from((Ipv4Addr::LOCALHOST, port)).to_string();
    host == own || host == format!("localhost:{port}")
}

async fn guard(State(shared): State<Arc<Shared>>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    if headers.contains_key(header::ORIGIN) || !is_own_host(headers, shared.port) {
        return refuse(StatusCode::FORBIDDEN, "only programs on this computer may use this");
    }
    let key = headers.get(KEY_HEADER).map(|k| k.as_bytes()).unwrap_or_default();
    if !is_equal(key, shared.key.as_bytes()) {
        return refuse(StatusCode::UNAUTHORIZED, "the key is missing or wrong");
    }
    let size = headers.get(header::CONTENT_LENGTH).and_then(|s| s.to_str().ok()?.parse().ok());
    if size.is_some_and(|size: u64| size > link::MAX_BYTES as u64) {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "that is too large (at most 1 GiB)");
    }
    next.run(request).await
}

async fn hello() -> Response {
    greet(link::FORMAT)
}

async fn hello_blender() -> Response {
    greet(link::OLDEST_FORMAT)
}

fn greet(format: u32) -> Response {
    axum::Json(serde_json::json!({
        "aether": env!("CARGO_PKG_VERSION"),
        "protocol": PROTOCOL,
        "format": format,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct Listener {
    file: String,
    #[serde(default)]
    app: String,
}

async fn news(State(shared): State<Arc<Shared>>, Query(listener): Query<Listener>) -> Response {
    let mut news = shared.news();
    // What was known is old.
    news.listeners.retain(|_, l| l.asked.elapsed() <= LISTENING);
    let file: String = listener.file.chars().take(128).collect();
    if news.listeners.len() >= MOST_LISTENERS && !news.listeners.contains_key(&file) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "too many files are linked at once");
    }
    let is_busy = news.is_busy;
    let now = Instant::now();
    let known = news.listeners.entry(file).or_insert_with(|| Listening {
        app: String::new(),
        asked: now,
        counted: None,
        changes: 0,
    });
    known.asked = now;
    known.app = listener.app.chars().take(64).collect();
    let answer = serde_json::json!({
        "changes": known.changes,
        "serial": known.counted.unwrap_or(0),
        "busy": is_busy,
    });
    drop(news);
    (shared.wake)();
    axum::Json(answer).into_response()
}

async fn known(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    ask(&shared, body, Ask::Known).await
}
async fn push(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    ask(&shared, body, Ask::Push).await
}
async fn pull(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    ask(&shared, body, Ask::Pull).await
}
async fn confirm(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    ask(&shared, body, Ask::Confirm).await
}

async fn ask(shared: &Shared, body: Bytes, kind: fn(Box<Package>) -> Ask) -> Response {
    // Reading a large package takes a while, and neither the editor nor other requests wait.
    let package = tokio::task::spawn_blocking(move || Package::read(&body)).await;
    let package = match package {
        Ok(Ok(package)) => Box::new(package),
        Ok(Err(error)) => return refuse(StatusCode::BAD_REQUEST, error.to_string()),
        Err(_) => return refuse(StatusCode::BAD_REQUEST, "the package cannot be read"),
    };
    let (reply, answer) = oneshot::channel();
    if shared.sender.send(Pending { ask: kind(package), reply }).is_err() {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "Aether is closing");
    }
    (shared.wake)();
    match tokio::time::timeout(REPLY_TIMEOUT, answer).await {
        Ok(Ok(Ok(body))) => ([(header::CONTENT_TYPE, "application/json")], body).into_response(),
        Ok(Ok(Err((status, text)))) => refuse(status, text),
        Ok(Err(_)) => refuse(StatusCode::SERVICE_UNAVAILABLE, "Aether is closing"),
        Err(_) => refuse(StatusCode::GATEWAY_TIMEOUT, "Aether did not answer in time"),
    }
}
