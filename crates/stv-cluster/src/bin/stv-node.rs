//! `stv-node`: a headless SportsTube render node.
//!
//! Runs a Mac's outputs for the operator app: it advertises itself on the
//! network (Bonjour), takes requests, and keeps playing whatever it was
//! told if the operator goes away. See `docs/nodes.md`.

use std::path::PathBuf;
use std::sync::Arc;

use stv_cluster::discovery::Advertiser;
use stv_cluster::protocol::DEFAULT_PORT;
use stv_cluster::{FileMedia, Media, Node, NodeClock, NodeConfig, Server, TestMedia, log};
use stv_engine::VideoFormat;

const USAGE: &str = "\
stv-node: a headless SportsTube render node

usage: stv-node [options]

  --name NAME          the node's name in the operator app
                       (default: this computer's name)
  --port PORT          TCP port to listen on (default 53210)
  --media DIR          a folder to look for clips in (repeatable)
  --no-discovery       don't advertise on the network (add the node by
                       address in the operator app)
  --test-media FORMAT  play test patterns instead of files (no Mac
                       needed); FORMAT is e.g. 720p50
  --help               this text
";

struct Args {
    name: Option<String>,
    port: u16,
    media: Vec<PathBuf>,
    discovery: bool,
    test_media: Option<VideoFormat>,
}

fn parse() -> Result<Args, String> {
    let mut args = Args {
        name: None,
        port: DEFAULT_PORT,
        media: Vec::new(),
        discovery: true,
        test_media: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--name" => args.name = Some(value()?),
            "--port" => {
                args.port = value()?
                    .parse()
                    .map_err(|_| "--port needs a number".to_string())?;
            }
            "--media" => args.media.push(PathBuf::from(value()?)),
            "--no-discovery" => args.discovery = false,
            "--test-media" => {
                let v = value()?;
                args.test_media =
                    Some(VideoFormat::from_name(&v).ok_or(format!("unknown format {v}"))?);
            }
            "--help" | "-h" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(args)
}

/// The computer's name ("Studio Mac mini"), or its host name.
fn computer_name() -> String {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    run("scutil", &["--get", "ComputerName"])
        .or_else(|| run("hostname", &["-s"]))
        .unwrap_or_else(|| "SportsTube node".into())
}

fn main() {
    let args = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("stv-node: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let name = args.name.unwrap_or_else(computer_name);
    let media: Arc<dyn Media> = match args.test_media {
        Some(format) => Arc::new(TestMedia { format }),
        None => Arc::new(FileMedia),
    };
    for dir in &args.media {
        if !dir.is_dir() {
            log(&format!(
                "warning: media folder {} not found",
                dir.display()
            ));
        }
    }
    let node = Node::start(
        NodeConfig {
            name: name.clone(),
            media_dirs: args.media,
            clock: NodeClock::Window,
        },
        media,
    );
    let server = match Server::start(Arc::clone(&node), &format!("0.0.0.0:{}", args.port)) {
        Ok(s) => s,
        Err(e) => {
            log(&format!("can't listen on port {}: {e}", args.port));
            std::process::exit(1);
        }
    };
    log(&format!(
        "SportsTube node \"{name}\" {} listening on {}",
        env!("CARGO_PKG_VERSION"),
        server.addr()
    ));
    let _advertiser = if args.discovery {
        match Advertiser::start(&name, server.addr().port()) {
            Ok(a) => {
                log("advertising on the network (Bonjour)");
                Some(a)
            }
            Err(e) => {
                log(&format!("not advertising: {e}"));
                None
            }
        }
    } else {
        None
    };
    loop {
        std::thread::park();
    }
}
