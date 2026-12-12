//! SportsTube render nodes (phase 2).
//!
//! Every Mac that outputs video runs a **node**: a headless program
//! (`stv-node`) that owns that Mac's outputs, decodes its own copy of the
//! media and plays what it's told. The operator app is the **controller**:
//! it holds the show and sends each node intents with a start time
//! ("output 1: play this clip from the top at node time T"), never frames.
//!
//! * [`protocol`]: requests and answers (JSON lines over TCP).
//! * [`Node`]: a node's outputs and media; [`Server`] puts it on the
//!   network.
//! * [`NodeLink`]: the operator's side of a node, remote
//!   ([`RemoteLink`]) or in the same process ([`LocalLink`]).
//! * [`clock`]: estimating each node's clock, and frame times.
//! * [`discovery`]: Bonjour advertising and browsing.
//! * [`Media`]: where clips come from (files, or test patterns).

pub mod clock;
pub mod discovery;
mod link;
mod media;
mod node;
pub mod protocol;
mod server;

pub use link::{LinkError, LinkStatus, LocalLink, NodeLink, RemoteLink, call};
pub use media::{FileMedia, Media, TestMedia};
pub use node::{Node, NodeClock, NodeConfig};
pub use server::{Server, log};

/// The name of the node inside the operator app.
pub const THIS_MAC: &str = "This Mac";
