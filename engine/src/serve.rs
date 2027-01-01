//! The page: forecasts as they are made, and those that were, for whoever
//! opens it in a browser. Looking is free. What asks something of the cluster
//! takes the key that is said when this starts.

use std::collections::VecDeque;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tower_http::compression::CompressionLayer;

use crate::cluster::{Change, Cluster};
use crate::forecast::{self, Options};
use crate::store::Store;

const PAGE: &str = include_str!("../../web/index.html");
const STYLE: &str = include_str!("../../web/nightcast.css");
const SCRIPT: &str = include_str!("../../web/nightcast.js");
const FONTS: [(&str, &[u8]); 4] = [
    ("ysabeau.woff2", include_bytes!("../../web/fonts/ysabeau.woff2")),
    ("b612.woff2", include_bytes!("../../web/fonts/b612.woff2")),
    ("b612-bold.woff2", include_bytes!("../../web/fonts/b612-bold.woff2")),
    ("b612-mono.woff2", include_bytes!("../../web/fonts/b612-mono.woff2")),
];

/// Who asks for changes has to name the key in this header, which no other
/// site's page can make a browser send here.
const KEY: &str = "x-nightcast-key";

/// How the page is for those who come without the key.
pub struct Guests {
    /// Whether they may have the nights of a forecast lived once more.
    pub public: bool,
    /// The forecast it opens with, when not with the newest.
    pub first: Option<String>,
}

struct Desk {
    cluster: Cluster,
    store: Store,
    key: String,
    guests: Guests,
    /// When guests had nights lived once more.
    asked: Mutex<VecDeque<Instant>>,
    /// The forecast that was begun from here last.
    making: Mutex<Option<JoinHandle<()>>>,
    /// Held while a remedy is done to a real server.
    doing: Arc<tokio::sync::Mutex<()>>,
}

type Shared = State<Arc<Desk>>;

/// An error as the page is told it.
struct Refused(StatusCode, String);

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "why": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for Refused {
    fn from(error: anyhow::Error) -> Self {
        Self(StatusCode::BAD_GATEWAY, format!("{error:#}"))
    }
}

/// Serves the page until `stop`. A forecast that was begun from it does not
/// outlive it, and is let clear up.
pub async fn serve(
    cluster: Cluster,
    store: Store,
    at: SocketAddr,
    guests: Guests,
    stop: Arc<AtomicBool>,
    say: impl Fn(&str),
) -> anyhow::Result<()> {
    let key = store.key()?;
    let desk = Arc::new(Desk {
        cluster,
        store,
        key: key.clone(),
        guests,
        asked: Mutex::default(),
        making: Mutex::default(),
        doing: Arc::default(),
    });
    let router = Router::new()
        .route("/", get(async || page("text/html; charset=utf-8", PAGE)))
        .route("/nightcast.css", get(async || page("text/css; charset=utf-8", STYLE)))
        .route("/nightcast.js", get(async || page("text/javascript; charset=utf-8", SCRIPT)))
        .route("/fonts/{name}", get(font))
        .route("/api/desk", get(desk_now))
        .route("/api/live", get(live))
        .route("/api/forecasts", post(begin))
        .route("/api/forecasts/{id}", get(one))
        .route("/api/forecasts/{id}/again", post(once_more))
        .route("/api/forecasts/{id}/apply", post(apply))
        .route("/api/stop", post(end))
        .layer(CompressionLayer::new())
        .with_state(desk.clone());
    let listener = tokio::net::TcpListener::bind(at).await?;
    say(&format!("http://{}/#key={key}", listener.local_addr()?));
    let stops = async {
        while !stop.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        served = axum::serve(listener, router).into_future() => return Ok(served?),
        () = stops => {}
    }
    let making = desk.making.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(making) = making.filter(|making| !making.is_finished()) {
        desk.store.ask_to_stop()?;
        making.await?;
    }
    Ok(())
}

fn page(kind: &'static str, words: &'static str) -> Response {
    const RULES: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
                         img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; \
                         frame-ancestors 'none'";
    let mut answer = ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], words).into_response();
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(RULES));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    answer
}

async fn font(Path(name): Path<String>) -> Response {
    match FONTS.iter().find(|(known, _)| *known == name) {
        Some((_, bytes)) => {
            ([(header::CONTENT_TYPE, "font/woff2"), (header::CACHE_CONTROL, "public, max-age=604800")], *bytes)
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Whether who asks knows the key. Takes as long whatever is wrong with it.
fn knows(desk: &Desk, headers: &HeaderMap) -> bool {
    let said = headers.get(KEY).map(HeaderValue::as_bytes).unwrap_or_default();
    let key = desk.key.as_bytes();
    said.len() == key.len() && said.iter().zip(key).fold(0, |wrong, (a, b)| wrong | (a ^ b)) == 0
}

fn may(desk: &Desk, headers: &HeaderMap) -> Result<(), Refused> {
    if knows(desk, headers) {
        Ok(())
    } else {
        Err(Refused(
            StatusCode::FORBIDDEN,
            "This page may only look: open it with the link that `nightcast serve` says.".into(),
        ))
    }
}

/// What the page begins with.
async fn desk_now(State(desk): Shared, headers: HeaderMap) -> Result<Json<Value>, Refused> {
    let knows = knows(&desk, &headers);
    let mut machines = desk.cluster.machines().await?;
    machines.sort_by(|a, b| a.name.cmp(&b.name));
    let machines: Vec<Value> = machines
        .iter()
        .filter(|_| knows)
        .map(|machine| json!({ "about": forecast::about(machine), "runs": machine.phase == virtax::Phase::Running }))
        .collect();
    let store = desk.store.clone();
    let (mut all, busy) =
        tokio::task::spawn_blocking(move || (store.all(), store.tells())).await.map_err(anyhow::Error::from)?;
    if let Some(at) = all.iter().position(|short| Some(&short.id) == desk.guests.first.as_ref()) {
        all[..=at].rotate_right(1);
    }
    Ok(Json(
        json!({ "machines": machines, "forecasts": all, "busy": busy, "knows": knows, "public": desk.guests.public, "version": env!("CARGO_PKG_VERSION") }),
    ))
}

async fn one(State(desk): Shared, Path(id): Path<String>) -> Result<Response, Refused> {
    let forecast = desk.store.get(&id).map_err(|error| Refused(StatusCode::NOT_FOUND, format!("{error:#}")))?;
    let words = crate::tell::words(&forecast);
    Ok(Json(json!({ "forecast": forecast, "words": words })).into_response())
}

/// All that is told of the forecast being made, from its beginning on, and of
/// those that come after it: each line as it comes, and packed all the same,
/// since whoever opens the page late has much to hear.
async fn live(State(desk): Shared, headers: HeaderMap) -> Response {
    let packs = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|known| known.to_str().ok())
        .is_some_and(|known| known.contains("gzip"));
    let pack = packs.then(|| GzEncoder::new(Vec::new(), Compression::fast()));
    let said = futures_util::stream::unfold(
        (desk.store.follow(), pack, Instant::now()),
        |(mut following, mut pack, mut last)| async move {
            let mut words = String::new();
            while words.is_empty() {
                for line in following.more().unwrap_or_default() {
                    words.push_str(&format!("data: {line}\n\n"));
                }
                if words.is_empty() && last.elapsed() > Duration::from_secs(10) {
                    // So that the page can tell silence from a connection that died without a word.
                    words.push_str("data: {\"type\":\"still\"}\n\n");
                }
                if words.is_empty() {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            }
            last = Instant::now();
            let bytes = match &mut pack {
                Some(pack) => pack
                    .write_all(words.as_bytes())
                    .and_then(|()| pack.flush())
                    .map(|()| std::mem::take(pack.get_mut())),
                None => Ok(words.into_bytes()),
            };
            Some((bytes, (following, pack, last)))
        },
    );
    let mut answer = Body::from_stream(said).into_response();
    let about = answer.headers_mut();
    about.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    about.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    about.insert("x-accel-buffering", HeaderValue::from_static("no"));
    if packs {
        about.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    answer
}

/// Has the first nights of a forecast lived once more, by new copies of its
/// capture. No server is touched by that, so it can be left to anybody.
async fn once_more(State(desk): Shared, headers: HeaderMap, Path(id): Path<String>) -> Result<StatusCode, Refused> {
    const AN_HOUR: usize = 20;
    if !desk.guests.public {
        may(&desk, &headers)?;
    }
    let of = desk.store.get(&id).map_err(|error| Refused(StatusCode::NOT_FOUND, format!("{error:#}")))?;
    if of.kept.is_none() {
        return Err(Refused(StatusCode::NOT_FOUND, "Its capture was not kept.".into()));
    }
    idle(&desk)?;
    if !knows(&desk, &headers) {
        let mut asked = desk.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.retain(|when| when.elapsed() < Duration::from_secs(3600));
        if asked.len() >= AN_HOUR {
            let why = format!("Others have had nights lived {AN_HOUR} times in this hour. Try again in a few minutes.");
            return Err(Refused(StatusCode::TOO_MANY_REQUESTS, why));
        }
        asked.push_back(Instant::now());
    }
    let (cluster, store) = (desk.cluster.clone(), desk.store.clone());
    let making = tokio::spawn(async move {
        let _ = forecast::again(cluster, &store, of, Arc::default()).await;
    });
    *desk.making.lock().unwrap_or_else(PoisonError::into_inner) = Some(making);
    Ok(StatusCode::ACCEPTED)
}

/// One at a time: each takes all the host has to spare.
fn idle(desk: &Desk) -> Result<(), Refused> {
    if desk.store.busy() {
        return Err(Refused(StatusCode::CONFLICT, "This host is busy with another forecast, or with a check.".into()));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Asked {
    machine: String,
    nights: Option<usize>,
    /// Hours to look ahead.
    hours: Option<f64>,
    check: Option<String>,
    port: Option<u16>,
    /// Where it keeps its access logs, when they are not to be looked for.
    #[serde(default)]
    logs: Vec<String>,
    /// Commands to try as remedies.
    #[serde(default)]
    tries: Vec<String>,
}

async fn begin(State(desk): Shared, headers: HeaderMap, Json(asked): Json<Asked>) -> Result<StatusCode, Refused> {
    let said = |words: Vec<String>| {
        words.into_iter().map(|word| word.trim().to_owned()).filter(|word| !word.is_empty()).collect::<Vec<_>>()
    };
    may(&desk, &headers)?;
    let (logs, tries) = (said(asked.logs), said(asked.tries));
    idle(&desk)?;
    let wrong = |why: &str| Refused(StatusCode::BAD_REQUEST, why.into());
    let nights = asked.nights.unwrap_or(24);
    if !(1..=200).contains(&nights) {
        return Err(wrong("Ask for 1 to 200 nights."));
    }
    if asked.hours.is_some_and(|hours| !(0.05..=72.0).contains(&hours)) {
        return Err(wrong("Look ahead for three minutes to three days."));
    }
    let options = Options {
        machine: asked.machine,
        logs,
        length: asked.hours.map(|hours| Duration::from_secs_f64(hours * 3600.0)),
        nights,
        port: asked.port,
        check: asked.check.filter(|check| check.starts_with('/')).unwrap_or_else(|| "/".into()),
        remedies: tries.into_iter().map(|command| Change::Command { command }).collect(),
        ..Options::default()
    };
    let (cluster, store) = (desk.cluster.clone(), desk.store.clone());
    let making = tokio::spawn(async move {
        // How it went is told in the store, to whoever looks.
        let _ = forecast::make(cluster, &store, options, Arc::new(|_| {}), Arc::default()).await;
    });
    *desk.making.lock().unwrap_or_else(PoisonError::into_inner) = Some(making);
    Ok(StatusCode::ACCEPTED)
}

/// Ends the forecast that is being made, be it from here or from a terminal.
async fn end(State(desk): Shared, headers: HeaderMap) -> Result<StatusCode, Refused> {
    may(&desk, &headers)?;
    desk.store.ask_to_stop()?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct Apply {
    /// The number of the remedy.
    remedy: usize,
}

async fn apply(
    State(desk): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(asked): Json<Apply>,
) -> Result<Json<Value>, Refused> {
    may(&desk, &headers)?;
    let twice = |why: &str| Refused(StatusCode::CONFLICT, why.into());
    let mine = desk.doing.clone().try_lock_owned().map_err(|_| twice("another is being done right now"))?;
    let forecast = desk.store.get(&id).map_err(|error| Refused(StatusCode::NOT_FOUND, format!("{error:#}")))?;
    let remedy = forecast
        .remedies
        .iter()
        .find(|remedy| remedy.number == asked.remedy)
        .ok_or_else(|| Refused(StatusCode::NOT_FOUND, "There is no such remedy.".into()))?;
    if remedy.done.is_some() {
        return Err(twice("it was done already"));
    }
    let (change, number) = (remedy.change.clone(), remedy.number);
    let done = json!({ "done": crate::tell::named(&change) });
    // A page that is closed takes its request with it. A server that was
    // stopped to be started again is started all the same.
    let doing = tokio::spawn(async move {
        let _mine = mine;
        let machine = desk.cluster.machine(&forecast.about.id).await?;
        desk.cluster.apply(&machine.id, &change).await?;
        desk.store.done(&forecast.id, number)
    });
    doing.await.map_err(anyhow::Error::from)??;
    Ok(Json(done))
}
