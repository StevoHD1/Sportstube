//! A node's network side: answers requests from operators over TCP.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::node::Node;
use crate::protocol::{PreviewHeader, Reply, Request};

/// Largest preview a node sends.
const MAX_PREVIEW: u32 = 1920;
/// Longest request line accepted.
const MAX_LINE: usize = 1 << 20;

/// A running server. Dropping it stops accepting and closes connections.
pub struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on `addr` (port 0 picks a free one).
    pub fn start(node: Arc<Node>, addr: &str) -> std::io::Result<Server> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_accept = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("stv-node-accept".into())
            .spawn(move || accept(listener, node, stop_accept))?;
        Ok(Server {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn accept(listener: TcpListener, node: Arc<Node>, stop: Arc<AtomicBool>) {
    let mut connections: Vec<JoinHandle<()>> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let node = Arc::clone(&node);
                let stop = Arc::clone(&stop);
                if let Ok(t) = std::thread::Builder::new()
                    .name("stv-node-connection".into())
                    .spawn(move || serve(stream, peer, &node, &stop))
                {
                    connections.push(t);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        connections.retain(|t| !t.is_finished());
    }
    for t in connections {
        let _ = t.join();
    }
}

fn serve(stream: TcpStream, peer: SocketAddr, node: &Node, stop: &AtomicBool) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    // Wake up now and then to notice the server stopping.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    log(&format!("{peer} connected"));
    while !stop.load(Ordering::Relaxed) {
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if line.len() > MAX_LINE {
                    break;
                }
                continue;
            }
            Err(_) => break,
        }
        if !line.ends_with('\n') {
            continue;
        }
        let ok = match serde_json::from_str::<Request>(line.trim()) {
            Ok(Request::Preview {
                channel,
                width,
                height,
            }) => send_preview(&mut writer, node, channel, width, height),
            Ok(request) => {
                let quiet = matches!(
                    request,
                    Request::Status { .. } | Request::Time | Request::Probe { .. }
                );
                if !quiet {
                    log(&format!("{peer}: {}", line.trim()));
                }
                let reply = match node.handle(request) {
                    Ok(v) => Reply::Ok(v),
                    Err(e) => {
                        log(&format!("{peer}: refused: {e}"));
                        Reply::Error(e)
                    }
                };
                send(&mut writer, &reply)
            }
            Err(e) => send(&mut writer, &Reply::Error(format!("bad request: {e}"))),
        };
        line.clear();
        if !ok {
            break;
        }
    }
    log(&format!("{peer} disconnected"));
}

fn send(writer: &mut TcpStream, reply: &Reply) -> bool {
    let mut text = serde_json::to_string(reply).unwrap_or_else(|_| r#"{"error":"?"}"#.into());
    text.push('\n');
    writer.write_all(text.as_bytes()).is_ok()
}

fn send_preview(writer: &mut TcpStream, node: &Node, channel: u32, w: u32, h: u32) -> bool {
    let (w, h) = (w.clamp(1, MAX_PREVIEW), h.clamp(1, MAX_PREVIEW));
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    if !node.preview(channel, &mut buf, w, h) {
        return send(writer, &Reply::Ok(serde_json::Value::Null));
    }
    let header = PreviewHeader {
        width: w,
        height: h,
        bytes: buf.len(),
    };
    let value = serde_json::to_value(header).unwrap_or_default();
    send(writer, &Reply::Ok(value)) && writer.write_all(&buf).is_ok()
}

/// A line on the node's log (standard error), with the time.
pub fn log(message: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    eprintln!("{h:02}:{m:02}:{s:02}Z {message}");
}
