//! Nodes in this process: offline (frames rendered by the test), and on
//! window clocks over TCP on loopback, as the operator app uses them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use stv_cluster::clock::first_frame_after;
use stv_cluster::protocol::{
    ChannelConfig, End, FileRef, Loaded, NodeEventKind, Probed, Request, Started,
};
use stv_cluster::{
    LocalLink, Node, NodeClock, NodeConfig, NodeLink, RemoteLink, Server, TestMedia, call,
};
use stv_engine::{PixelFormat, VideoFormat};

const FORMAT: VideoFormat = VideoFormat::Hd720p50;

fn node(name: &str, clock: NodeClock) -> Arc<Node> {
    Node::start(
        NodeConfig {
            name: name.into(),
            media_dirs: Vec::new(),
            clock,
        },
        Arc::new(TestMedia { format: FORMAT }),
    )
}

fn config() -> ChannelConfig {
    ChannelConfig {
        format: FORMAT.name(),
        keyed: true,
        audio_channels: 2,
        players: 2,
        preroll_depth: 4,
    }
}

fn load(link: &dyn NodeLink, key: &str, file: &str) -> Loaded {
    call(
        link,
        &Request::Load {
            channel: 0,
            players: vec![0, 1],
            key: key.into(),
            label: key.into(),
            file: FileRef::new(file),
            end: End::Stop,
        },
    )
    .unwrap()
}

fn wait_for(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_offline_node_plays_what_it_is_told() {
    let node = node("Test", NodeClock::Offline);
    let link = LocalLink::new(Arc::clone(&node));
    link.request(&Request::Configure {
        channel: 0,
        config: config(),
    })
    .unwrap();
    // The same config again changes nothing (the program stays ours).
    let mut program = node.take_program(0).unwrap();
    link.request(&Request::Configure {
        channel: 0,
        config: config(),
    })
    .unwrap();
    assert!(node.take_program(0).is_none());

    let a = load(&link, "a", "test:20:5");
    assert_eq!((a.player, a.reused), (0, false));
    // Loading the same key again finds it.
    assert!(load(&link, "a", "test:20:5").reused);
    let started: Started = call(
        &link,
        &Request::Play {
            channel: 0,
            player: 0,
            fade_in: 0,
            at: None,
            replace: vec![1],
        },
    )
    .unwrap();
    let mut picture = vec![0u8; PixelFormat::Bgra8.frame_bytes(FORMAT.width(), FORMAT.height())];
    let mut audio = vec![0i32; 4096];
    let row_bytes = PixelFormat::Bgra8.row_bytes(FORMAT.width());
    for f in 0..=started.frame + 2 {
        let mut target = stv_backend::video::Target {
            data: &mut picture,
            row_bytes,
            width: FORMAT.width(),
            height: FORMAT.height(),
            pixel: PixelFormat::Bgra8,
        };
        program.render(f, &mut target, &mut audio);
        std::thread::sleep(Duration::from_millis(5));
    }
    let tag = u32::from_le_bytes(picture[8..12].try_into().unwrap());
    assert_eq!(tag, 5);
    let events = link.take_events(0);
    assert!(
        events
            .iter()
            .any(|e| e.kind == NodeEventKind::Started && e.frame == started.frame)
    );
    assert!(link.take_events(0).is_empty());
    let status = link.channel_status(0).unwrap();
    assert_eq!(status.players[0].key.as_deref(), Some("a"));
    assert!(!status.players[0].free);
    assert!(status.players[1].free);

    // Missing files and unfit clips are refused with a reason.
    let missing = link
        .request(&Request::Load {
            channel: 0,
            players: vec![1],
            key: "b".into(),
            label: "b".into(),
            file: FileRef::new("/nowhere/clip.mov"),
            end: End::Stop,
        })
        .unwrap_err();
    assert!(
        missing.to_string().contains("isn't on this node"),
        "{missing}"
    );
    let probed: Vec<Probed> = call(
        &link,
        &Request::Probe {
            files: vec![FileRef::new("test:10:1"), FileRef::new("/nowhere.mov")],
        },
    )
    .unwrap();
    assert!(probed[0].info.is_some());
    assert!(probed[1].error.is_some());
}

#[test]
fn a_remote_node_over_tcp() {
    let node = node("Remote", NodeClock::Window);
    let server = Server::start(Arc::clone(&node), "127.0.0.1:0").unwrap();
    let link = RemoteLink::new("Remote", Some(server.addr().to_string()));
    wait_for("the link", Duration::from_secs(5), || {
        link.link_status().state == "online"
    });
    let generation = link.generation();
    assert!(generation >= 1);
    let status = link.link_status();
    assert!(status.rtt_ms.unwrap() < 100.0);

    link.request(&Request::Configure {
        channel: 0,
        config: config(),
    })
    .unwrap();
    wait_for("status", Duration::from_secs(5), || {
        link.channel_status(0).is_some_and(|s| s.timing.is_some())
    });
    let loaded = load(&link, "clip", "test:500:9");

    // Start on a frame boundary 200 ms from now, on the node's clock.
    let timing = link.channel_status(0).unwrap().timing.unwrap();
    let rate = FORMAT.frame_rate();
    let wanted = link.node_now().unwrap() + 200_000_000;
    let (frame, at) = first_frame_after(timing, rate, wanted);
    let started: Started = call(
        &link,
        &Request::Play {
            channel: 0,
            player: loaded.player,
            fade_in: 0,
            at: Some(at),
            replace: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(started.late, 0);
    assert_eq!(started.frame, frame);
    assert_eq!(started.at, Some(at));
    assert_eq!(node.frame_time(0, frame), Some(at));

    wait_for("the start event", Duration::from_secs(5), || {
        link.take_events(0)
            .iter()
            .any(|e| e.kind == NodeEventKind::Started && e.frame == frame)
    });
    let mut picture = vec![0u8; 64 * 36 * 4];
    wait_for("a preview", Duration::from_secs(5), || {
        link.preview(0, &mut picture, 64, 36)
    });

    // The node goes away and comes back: the link reconnects.
    drop(server);
    wait_for("the link to notice", Duration::from_secs(5), || {
        link.link_status().state != "online"
    });
    assert!(link.request(&Request::Hello).is_err());
    let server = Server::start(Arc::clone(&node), &status.address.unwrap()).unwrap();
    wait_for("the link to come back", Duration::from_secs(10), || {
        link.link_status().state == "online"
    });
    assert!(link.generation() > generation);
    // What it was playing carried on.
    assert_eq!(
        link.channel_status(0).unwrap().players[loaded.player as usize]
            .key
            .as_deref(),
        Some("clip")
    );
    link.request(&Request::Hello).unwrap();
    drop(server);
}

#[test]
fn two_nodes_start_together() {
    let a = node("A", NodeClock::Window);
    let b = node("B", NodeClock::Window);
    let servers = [
        Server::start(Arc::clone(&a), "127.0.0.1:0").unwrap(),
        Server::start(Arc::clone(&b), "127.0.0.1:0").unwrap(),
    ];
    let links: Vec<RemoteLink> = servers
        .iter()
        .zip(["A", "B"])
        .map(|(s, n)| RemoteLink::new(n, Some(s.addr().to_string())))
        .collect();
    for link in &links {
        wait_for("the links", Duration::from_secs(5), || {
            link.link_status().state == "online"
        });
        link.request(&Request::Configure {
            channel: 0,
            config: config(),
        })
        .unwrap();
        load(link, "clip", "test:500:1");
    }
    for link in &links {
        wait_for("timing", Duration::from_secs(5), || {
            link.channel_status(0).is_some_and(|s| s.timing.is_some())
        });
    }
    // One instant on the operator's clock, 200 ms ahead, as each node's
    // time: here both "nodes" share this process's clock, so the starts
    // can be compared directly.
    let reference = Instant::now() + Duration::from_millis(200);
    let mut shown = Vec::new();
    for (link, node) in links.iter().zip([&a, &b]) {
        let at = node.now() + (reference - Instant::now()).as_nanos() as i64;
        let started: Started = call(
            link,
            &Request::Play {
                channel: 0,
                player: 0,
                fade_in: 0,
                at: Some(at),
                replace: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(started.late, 0);
        // When that frame is shown, back on this process's clock.
        let offset = started.at.unwrap() - node.now();
        shown.push(Instant::now() + Duration::from_nanos(offset.max(0) as u64));
    }
    // The two window outputs aren't genlocked: their frames are shown at
    // different phases, so the starts are within one frame (with genlock
    // they'd be the same frame).
    let gap = if shown[0] > shown[1] {
        shown[0] - shown[1]
    } else {
        shown[1] - shown[0]
    };
    assert!(gap <= Duration::from_millis(21), "{gap:?} apart");
}
