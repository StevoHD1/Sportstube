# Render nodes

Every Mac that outputs video runs **`stv-node`**, a headless program
that owns that Mac's outputs. The **operator app** (SportsTube.app) holds
the show and tells the nodes what to play and when. Add a Mac, and you've
added its outputs.

```
 operator Mac (SportsTube.app)          render Macs (stv-node, no screen needed)
 ┌──────────────────────────┐   LAN    ┌──────────────────────┐
 │ show, pads, rundown, log │ ───────▶ │ Rack 1: outputs 1–4  │──▶ SDI
 │ "This Mac" (window)      │ ◀─────── │ Rack 2: outputs 1–4  │──▶ SDI
 └──────────────────────────┘ status,  └──────────────────────┘
                              previews        ▲ genlock reference
```

- **Commands, not video, go over the network.** Each node has its own
  copy of the media and decodes it itself.
- **Starts are frame-locked.** The app keeps an estimate of each node's
  clock (accurate to well under a millisecond on a wired LAN) and sends
  "start at this time", a few frames ahead (the show's **start delay**,
  6 frames by default). Each node starts on the frame shown at that time.
  With every card locked to the same genlock reference, outputs on
  different Macs start on the same frame.
- **One GO, many outputs.** A rundown line can hold pads on several
  outputs (right-click a pad, **Add to Last Rundown Line**). GO picks one
  instant and gives each node that instant on its own clock, so the whole
  line starts on one frame.
- **Nodes keep playing if the operator goes away.** A node does what it
  was told; if the app quits or the network drops, what's on air carries
  on, and the app picks up where things are when it reconnects.
- **This Mac** is a node inside the app: a show can play entirely on the
  operator's Mac (in a window, until DeckLink output arrives), entirely
  on nodes, or both.

## Setting up a node

On each render Mac (macOS 14.2 or later):

1. Download **SportsTube-Node-&lt;version&gt;.zip** (from a release, or a CI
   run's **SportsTube-Node-macOS** artifact) and unzip it.
2. In Terminal, in that folder:

   ```sh
   sudo ./install-node.sh --name "Rack 1" --media "/Users/Shared/SportsTube Media"
   ```

   This installs `stv-node` as a launchd daemon: it starts when the Mac
   starts (nobody needs to log in), restarts if it stops, and keeps the
   Mac awake. Run it again to change the name or media folder;
   `sudo ./uninstall-node.sh` removes it.
3. Copy the show's clips into the media folder. A node looks for a clip
   at the same path as on the operator's Mac, then in its media folder at
   the same place relative to the show file, then in its media folder by
   name. **Preflight** in the app checks every node has every clip, and
   that each copy is the same size as the operator's.
4. Leave it. `tail -f /Library/Logs/SportsTube/node.log` shows what it's
   doing.

For a headless Mac: in **System Settings → Energy**, turn on **Start up
automatically after a power failure**, and set up Screen Sharing for the
rare time you need the desktop.

To try a node without installing it: `./stv-node --name Test --media
~/Movies` (Ctrl-C stops it). `--test-media 1080p59.94` plays test
patterns instead of files, so it runs anywhere, even without clips.

## Using nodes in the app

- **Nodes** (tab at the bottom of the Show screen) lists nodes found on
  the network, with their state, round trip and version.
- **Outputs…** names the show's outputs and puts each on a node and
  output number. A pad plays on the output chosen in its editor.
- Nodes on another subnet, or where Bonjour is blocked, can be **added by
  address** in **Outputs…** (`host` or `host:port`; the port is 53210).
- Each output's monitor shows its node's state and how far the clock
  estimate can be off. Under half a frame (about 8 ms at 59.94), outputs
  on different nodes start on the same frame.

## The network

- Wired Ethernet, on one switch if possible. Wi-Fi works for trying it,
  not for a show.
- Nodes listen on TCP port **53210** and advertise `_sportstube._tcp`
  with Bonjour. A firewall must let both through.
- There's no password yet: put the nodes on a production network, not a
  public one.

## Without a card (for now)

Until DeckLink output arrives, a node's outputs run on its own clock (as
the window output does) and aren't shown anywhere on the node; the
operator app shows their pictures. Starts are still timed, but without a
shared reference the nodes' frames aren't in phase, so starts on
different nodes are within one frame of each other, not on the same
frame. With DeckLink cards locked to house reference, they're exact.
