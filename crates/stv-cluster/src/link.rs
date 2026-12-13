//! The operator's side of a node: [`NodeLink`], over the network
//! ([`RemoteLink`]) or to a node in the same process ([`LocalLink`],
//! "This Mac").
//!
//! A remote link keeps three connections, so nothing waits behind
//! anything else: commands (sent when the operator acts), status (polled
//! ten times a second, with the clock pings), and previews (fetched only
//! while the app shows them). Each reconnects by itself.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::clock::ClockEstimate;
use crate::node::Node;
use crate::protocol::{
    ChannelStatus, NodeEvent, NodeInfo, NodeStatus, PROTOCOL_VERSION, PreviewHeader, Reply, Request,
};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a command may take (loading probes a file and reads its
/// audio, so it gets longer).
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
const STATUS_EVERY: Duration = Duration::from_millis(100);
const CLOCK_EVERY: Duration = Duration::from_secs(2);
const RETRY_EVERY: Duration = Duration::from_secs(1);
/// Previews are fetched while asked for within this long.
const PREVIEW_INTEREST: Duration = Duration::from_secs(1);
const PREVIEW_EVERY: Duration = Duration::from_millis(80);
/// Events kept per channel until the session reads them.
const MAX_PENDING_EVENTS: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The node can't be reached.
    Offline(String),
    /// The node refused (its message).
    Node(String),
    /// The node said something this app doesn't understand.
    Protocol(String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline(e) => write!(f, "node offline: {e}"),
            Self::Node(e) => write!(f, "{e}"),
            Self::Protocol(e) => write!(f, "node protocol error: {e}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// How a link is doing, for the operator.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkStatus {
    pub node: String,
    /// "local", "connecting", "online" or "offline".
    pub state: &'static str,
    pub address: Option<String>,
    pub version: Option<String>,
    /// Round trip of the best recent clock ping, milliseconds.
    pub rtt_ms: Option<f64>,
    /// How far the node's clock estimate can be off, milliseconds.
    pub clock_error_ms: Option<f64>,
    pub error: Option<String>,
}

/// One node, from the operator's side.
pub trait NodeLink: Send + Sync {
    fn name(&self) -> &str;
    /// Sends a request and waits for the answer. Not for previews.
    fn request(&self, request: &Request) -> Result<serde_json::Value, LinkError>;
    fn link_status(&self) -> LinkStatus;
    /// The channel's latest status (polled for remote nodes), without its
    /// events.
    fn channel_status(&self, channel: u32) -> Option<ChannelStatus>;
    /// The channel's events since the last call.
    fn take_events(&self, channel: u32) -> Vec<NodeEvent>;
    /// The channel's newest picture, scaled into `dst` (BGRA). Asking
    /// starts fetching previews from a remote node; the first calls may
    /// return false.
    fn preview(&self, channel: u32, dst: &mut [u8], width: u32, height: u32) -> bool;
    /// The node's clock now, as best this side knows it.
    fn node_now(&self) -> Option<i64> {
        self.node_time_at(Instant::now())
    }
    /// The node's clock at `t` on this Mac's clock, as best this side
    /// knows it. One instant here, turned into each node's time, is how
    /// outputs on different nodes start together.
    fn node_time_at(&self, t: Instant) -> Option<i64>;
    /// Goes up each time the link (re)connects: what the node has
    /// loaded may have changed, and its outputs need configuring.
    fn generation(&self) -> u64;
    /// Tells a remote link where the node is (from discovery or the show).
    fn set_address(&self, _address: Option<String>) {}
}

/// Sends `request` and reads the answer as `T`.
pub fn call<T: DeserializeOwned>(link: &dyn NodeLink, request: &Request) -> Result<T, LinkError> {
    let value = link.request(request)?;
    serde_json::from_value(value).map_err(|e| LinkError::Protocol(e.to_string()))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------
// In the same process
// ---------------------------------------------------------------------

/// A node in this process ("This Mac").
pub struct LocalLink {
    node: Arc<Node>,
    cursors: Mutex<HashMap<u32, u64>>,
}

impl LocalLink {
    pub fn new(node: Arc<Node>) -> Self {
        Self {
            node,
            cursors: Mutex::new(HashMap::new()),
        }
    }

    pub fn node(&self) -> &Arc<Node> {
        &self.node
    }
}

impl NodeLink for LocalLink {
    fn name(&self) -> &str {
        self.node.name()
    }

    fn request(&self, request: &Request) -> Result<serde_json::Value, LinkError> {
        self.node.handle(request.clone()).map_err(LinkError::Node)
    }

    fn link_status(&self) -> LinkStatus {
        LinkStatus {
            node: self.node.name().into(),
            state: "local",
            address: None,
            version: Some(env!("CARGO_PKG_VERSION").into()),
            rtt_ms: None,
            clock_error_ms: None,
            error: None,
        }
    }

    fn channel_status(&self, channel: u32) -> Option<ChannelStatus> {
        let mut status = self.node.status(&[(channel, u64::MAX)]);
        let i = status.channels.iter().position(|c| c.channel == channel)?;
        Some(status.channels.swap_remove(i))
    }

    fn take_events(&self, channel: u32) -> Vec<NodeEvent> {
        let mut cursors = lock(&self.cursors);
        let cursor = cursors.entry(channel).or_insert(0);
        let status = self.node.status(&[(channel, *cursor)]);
        let Some(ch) = status.channels.into_iter().find(|c| c.channel == channel) else {
            return Vec::new();
        };
        *cursor = ch.next;
        ch.events
    }

    fn preview(&self, channel: u32, dst: &mut [u8], width: u32, height: u32) -> bool {
        self.node.preview(channel, dst, width, height)
    }

    fn node_time_at(&self, t: Instant) -> Option<i64> {
        Some(self.node.time_at(t))
    }

    fn generation(&self) -> u64 {
        1
    }
}

// ---------------------------------------------------------------------
// Over the network
// ---------------------------------------------------------------------

/// A request/answer connection to a node.
struct Conn {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Conn {
    fn open(address: &str) -> Result<Conn, LinkError> {
        let addr = address
            .to_socket_addrs()
            .map_err(|e| LinkError::Offline(format!("{address}: {e}")))?
            .next()
            .ok_or_else(|| LinkError::Offline(format!("{address}: no address")))?;
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| LinkError::Offline(format!("{address}: {e}")))?;
        let _ = stream.set_nodelay(true);
        let writer = stream
            .try_clone()
            .map_err(|e| LinkError::Offline(e.to_string()))?;
        Ok(Conn {
            reader: BufReader::new(stream),
            writer,
        })
    }

    fn send(
        &mut self,
        request: &Request,
        timeout: Duration,
    ) -> Result<serde_json::Value, LinkError> {
        let mut line =
            serde_json::to_string(request).map_err(|e| LinkError::Protocol(e.to_string()))?;
        line.push('\n');
        let _ = self.writer.set_read_timeout(Some(timeout));
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| LinkError::Offline(e.to_string()))?;
        let mut answer = String::new();
        match self.reader.read_line(&mut answer) {
            Ok(0) => return Err(LinkError::Offline("the node closed the connection".into())),
            Ok(_) => {}
            Err(e) => return Err(LinkError::Offline(e.to_string())),
        }
        match serde_json::from_str::<Reply>(answer.trim()) {
            Ok(Reply::Ok(v)) => Ok(v),
            Ok(Reply::Error(e)) => Err(LinkError::Node(e)),
            Err(e) => Err(LinkError::Protocol(e.to_string())),
        }
    }

    fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>, LinkError> {
        let mut buf = vec![0u8; n];
        self.reader
            .read_exact(&mut buf)
            .map_err(|e| LinkError::Offline(e.to_string()))?;
        Ok(buf)
    }
}

#[derive(Default)]
struct Polled {
    online: bool,
    connecting: bool,
    error: Option<String>,
    info: Option<NodeInfo>,
    channels: HashMap<u32, ChannelStatus>,
    events: HashMap<u32, Vec<NodeEvent>>,
    cursors: HashMap<u32, u64>,
}

struct Picture {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

#[derive(Default)]
struct Previews {
    /// Channel → size wanted and when it was last asked for.
    wanted: HashMap<u32, (u32, u32, Instant)>,
    pictures: HashMap<u32, Picture>,
}

struct Shared {
    name: String,
    epoch: Instant,
    address: Mutex<Option<String>>,
    command: Mutex<Option<(u64, Conn)>>,
    polled: Mutex<Polled>,
    clock: Mutex<ClockEstimate>,
    previews: Mutex<Previews>,
    generation: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn local_now(&self) -> i64 {
        i64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(i64::MAX)
    }

    fn address(&self) -> Option<String> {
        lock(&self.address).clone()
    }
}

/// A node over the network.
pub struct RemoteLink {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl RemoteLink {
    /// A link to the node called `name`, at `address` ("host:port") if
    /// known yet. It connects in the background and keeps trying.
    pub fn new(name: &str, address: Option<String>) -> RemoteLink {
        let shared = Arc::new(Shared {
            name: name.into(),
            epoch: Instant::now(),
            address: Mutex::new(address),
            command: Mutex::new(None),
            polled: Mutex::new(Polled {
                connecting: true,
                ..Polled::default()
            }),
            clock: Mutex::new(ClockEstimate::default()),
            previews: Mutex::new(Previews::default()),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let mut threads = Vec::new();
        let s = Arc::clone(&shared);
        if let Ok(t) = std::thread::Builder::new()
            .name("stv-link-status".into())
            .spawn(move || poll_loop(&s))
        {
            threads.push(t);
        }
        let s = Arc::clone(&shared);
        if let Ok(t) = std::thread::Builder::new()
            .name("stv-link-preview".into())
            .spawn(move || preview_loop(&s))
        {
            threads.push(t);
        }
        RemoteLink { shared, threads }
    }
}

impl Drop for RemoteLink {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Sleeps up to `d`, waking early if the link is dropped.
fn nap(shared: &Shared, d: Duration) {
    let until = Instant::now() + d;
    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= until {
            break;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(50)));
    }
}

fn poll_loop(shared: &Shared) {
    while !shared.stop.load(Ordering::Relaxed) {
        let Some(address) = shared.address() else {
            {
                let mut p = lock(&shared.polled);
                p.online = false;
                p.connecting = false;
                p.error = Some("not found on the network yet".into());
            }
            nap(shared, RETRY_EVERY);
            continue;
        };
        let session = Conn::open(&address).and_then(|mut conn| {
            let info: NodeInfo =
                serde_json::from_value(conn.send(&Request::Hello, COMMAND_TIMEOUT)?)
                    .map_err(|e| LinkError::Protocol(e.to_string()))?;
            if info.protocol != PROTOCOL_VERSION {
                return Err(LinkError::Protocol(format!(
                    "the node runs SportsTube {} (protocol {}); this app speaks protocol {}",
                    info.version, info.protocol, PROTOCOL_VERSION
                )));
            }
            Ok((conn, info))
        });
        let (mut conn, info) = match session {
            Ok(x) => x,
            Err(e) => {
                {
                    let mut p = lock(&shared.polled);
                    p.online = false;
                    p.connecting = false;
                    p.error = Some(e.to_string());
                }
                nap(shared, RETRY_EVERY);
                continue;
            }
        };
        *lock(&shared.clock) = ClockEstimate::default();
        let result = (|| -> Result<(), LinkError> {
            sync_clock(shared, &mut conn, 8)?;
            {
                let mut p = lock(&shared.polled);
                p.info = Some(info);
                p.error = None;
                p.connecting = false;
                // Events from before were for the old connection.
                p.cursors.clear();
                p.channels.clear();
            }
            poll_status(shared, &mut conn, true)?;
            shared.generation.fetch_add(1, Ordering::Relaxed);
            lock(&shared.polled).online = true;
            let mut last_clock = Instant::now();
            while !shared.stop.load(Ordering::Relaxed) {
                nap(shared, STATUS_EVERY);
                if last_clock.elapsed() >= CLOCK_EVERY {
                    sync_clock(shared, &mut conn, 3)?;
                    last_clock = Instant::now();
                }
                poll_status(shared, &mut conn, false)?;
                if shared.address().as_deref() != Some(address.as_str()) {
                    return Err(LinkError::Offline("the node moved".into()));
                }
            }
            Ok(())
        })();
        let mut p = lock(&shared.polled);
        p.online = false;
        if let Err(e) = result {
            p.error = Some(e.to_string());
        }
    }
}

/// `pings` clock pings; the estimate keeps the best recent ones.
fn sync_clock(shared: &Shared, conn: &mut Conn, pings: usize) -> Result<(), LinkError> {
    for _ in 0..pings {
        let sent = shared.local_now();
        let node: i64 = serde_json::from_value(conn.send(&Request::Time, COMMAND_TIMEOUT)?)
            .map_err(|e| LinkError::Protocol(e.to_string()))?;
        let received = shared.local_now();
        lock(&shared.clock).add(sent, node, received);
    }
    Ok(())
}

fn poll_status(shared: &Shared, conn: &mut Conn, first: bool) -> Result<(), LinkError> {
    let since: Vec<(u32, u64)> = if first {
        Vec::new()
    } else {
        lock(&shared.polled)
            .cursors
            .iter()
            .map(|(&c, &s)| (c, s))
            .collect()
    };
    let status: NodeStatus =
        serde_json::from_value(conn.send(&Request::Status { since }, COMMAND_TIMEOUT)?)
            .map_err(|e| LinkError::Protocol(e.to_string()))?;
    let mut p = lock(&shared.polled);
    p.channels.clear();
    for mut ch in status.channels {
        let events = std::mem::take(&mut ch.events);
        p.cursors.insert(ch.channel, ch.next);
        if !first {
            // The first poll only finds where the logs are: what happened
            // before we connected isn't ours to report.
            let pending = p.events.entry(ch.channel).or_default();
            pending.extend(events);
            if pending.len() > MAX_PENDING_EVENTS {
                let extra = pending.len() - MAX_PENDING_EVENTS;
                pending.drain(..extra);
            }
        }
        p.channels.insert(ch.channel, ch);
    }
    Ok(())
}

fn preview_loop(shared: &Shared) {
    let mut conn: Option<(String, Conn)> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        nap(shared, PREVIEW_EVERY);
        let wanted: Vec<(u32, u32, u32)> = {
            let mut pv = lock(&shared.previews);
            pv.wanted
                .retain(|_, (_, _, at)| at.elapsed() < PREVIEW_INTEREST);
            pv.wanted.iter().map(|(&c, &(w, h, _))| (c, w, h)).collect()
        };
        if wanted.is_empty() || !lock(&shared.polled).online {
            conn = None;
            continue;
        }
        let Some(address) = shared.address() else {
            continue;
        };
        if conn.as_ref().is_none_or(|(a, _)| *a != address) {
            match Conn::open(&address) {
                Ok(c) => conn = Some((address, c)),
                Err(_) => {
                    nap(shared, RETRY_EVERY);
                    continue;
                }
            }
        }
        let Some((_, c)) = conn.as_mut() else {
            continue;
        };
        for (channel, width, height) in wanted {
            let request = Request::Preview {
                channel,
                width,
                height,
            };
            let picture = c.send(&request, COMMAND_TIMEOUT).and_then(|v| {
                if v.is_null() {
                    return Ok(None);
                }
                let h: PreviewHeader =
                    serde_json::from_value(v).map_err(|e| LinkError::Protocol(e.to_string()))?;
                let data = c.read_bytes(h.bytes)?;
                Ok(Some(Picture {
                    width: h.width,
                    height: h.height,
                    data,
                }))
            });
            match picture {
                Ok(Some(p)) => {
                    lock(&shared.previews).pictures.insert(channel, p);
                }
                Ok(None) => {}
                Err(_) => {
                    conn = None;
                    break;
                }
            }
        }
    }
}

/// Nearest-neighbour scaling of a BGRA picture.
fn scale(src: &Picture, dst: &mut [u8], width: u32, height: u32) -> bool {
    let (w, h) = (width as usize, height as usize);
    let (sw, sh) = (src.width as usize, src.height as usize);
    if w == 0
        || h == 0
        || sw == 0
        || sh == 0
        || dst.len() < w * h * 4
        || src.data.len() < sw * sh * 4
    {
        return false;
    }
    for (y, row) in dst.chunks_exact_mut(w * 4).take(h).enumerate() {
        let sy = y * sh / h;
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let sx = x * sw / w;
            let i = (sy * sw + sx) * 4;
            px.copy_from_slice(&src.data[i..i + 4]);
        }
    }
    true
}

impl NodeLink for RemoteLink {
    fn name(&self) -> &str {
        &self.shared.name
    }

    fn request(&self, request: &Request) -> Result<serde_json::Value, LinkError> {
        let s = &self.shared;
        if !lock(&s.polled).online {
            let why = lock(&s.polled).error.clone();
            return Err(LinkError::Offline(
                why.unwrap_or_else(|| "connecting".into()),
            ));
        }
        let address = s
            .address()
            .ok_or_else(|| LinkError::Offline(format!("{} isn't on the network", s.name)))?;
        let generation = s.generation.load(Ordering::Relaxed);
        let mut command = lock(&s.command);
        // A connection from before the node went away may be dead.
        if command.as_ref().is_some_and(|(g, _)| *g != generation) {
            *command = None;
        }
        if command.is_none() {
            *command = Some((generation, Conn::open(&address)?));
        }
        let timeout = match request {
            Request::Load { .. } | Request::Probe { .. } | Request::Configure { .. } => {
                LOAD_TIMEOUT
            }
            _ => COMMAND_TIMEOUT,
        };
        let Some((_, conn)) = command.as_mut() else {
            return Err(LinkError::Offline("no connection".into()));
        };
        let result = conn.send(request, timeout);
        if matches!(result, Err(LinkError::Offline(_) | LinkError::Protocol(_))) {
            *command = None;
        }
        result
    }

    fn link_status(&self) -> LinkStatus {
        let s = &self.shared;
        let p = lock(&s.polled);
        let clock = lock(&s.clock);
        LinkStatus {
            node: s.name.clone(),
            state: if p.online {
                "online"
            } else if p.connecting {
                "connecting"
            } else {
                "offline"
            },
            address: s.address(),
            version: p.info.as_ref().map(|i| i.version.clone()),
            rtt_ms: clock.rtt().map(|ns| ns as f64 / 1e6),
            clock_error_ms: clock.error().map(|ns| ns as f64 / 1e6),
            error: p.error.clone(),
        }
    }

    fn channel_status(&self, channel: u32) -> Option<ChannelStatus> {
        let p = lock(&self.shared.polled);
        if !p.online {
            return None;
        }
        p.channels.get(&channel).cloned()
    }

    fn take_events(&self, channel: u32) -> Vec<NodeEvent> {
        lock(&self.shared.polled)
            .events
            .remove(&channel)
            .unwrap_or_default()
    }

    fn preview(&self, channel: u32, dst: &mut [u8], width: u32, height: u32) -> bool {
        let mut pv = lock(&self.shared.previews);
        pv.wanted
            .insert(channel, (width.min(640), height.min(360), Instant::now()));
        match pv.pictures.get(&channel) {
            Some(p) => scale(p, dst, width, height),
            None => false,
        }
    }

    fn node_time_at(&self, t: Instant) -> Option<i64> {
        if !lock(&self.shared.polled).online {
            return None;
        }
        let offset = lock(&self.shared.clock).offset()?;
        let local = if t >= self.shared.epoch {
            i64::try_from((t - self.shared.epoch).as_nanos()).ok()?
        } else {
            -i64::try_from((self.shared.epoch - t).as_nanos()).ok()?
        };
        Some(local + offset)
    }

    fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Relaxed)
    }

    fn set_address(&self, address: Option<String>) {
        let mut a = lock(&self.shared.address);
        if *a != address {
            *a = address;
        }
    }
}
