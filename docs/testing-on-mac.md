# Testing on a Mac

Each milestone that needs a Mac or a DeckLink card adds its checks here.
Install the latest build first (`docs/install.md`).

## Milestone 1.0: the app opens

1. Open SportsTube.
2. The window shows **SportsTube**, **Core 0.1.0** and "DeckLink output
   not built in yet".
3. If it says "The app and its core don't match", report it: the build
   is broken.

## Milestone 1.2: decoding ProRes (Mac mini)

This measures how many clips the Mac mini can decode at once, which sets
how many layers each output can play. Close other apps first.

You need some ProRes clips like the ones you'll play: ideally 1080p59.94
ProRes 422 HQ, a ProRes 4444 clip with transparency, and the same at
2160p if you'll use 4K. If you don't have any, CI makes test clips:
`scripts/make-test-media.sh <folder>` (needs `brew install ffmpeg`).

1. Open SportsTube. Under **Media check**, pick the output format you'll
   use (e.g. **1080p59.94**).
2. Click **Choose Clip…** and pick a clip. Check the details: codec,
   size, rate, length, alpha, audio channels. They should match what you
   know about the clip.
   - If the clip doesn't fit the output format, an orange line says why.
     Try a format that matches, and one that doesn't.
3. Set **Streams** to 1. For a clip with alpha, **Fill + key (BGRA)** is
   on. Click **Run Decode Test**. It takes a few seconds.
4. Raise **Streams** and run again until the result turns red ("does NOT
   keep up"). Note the highest number that stays green.
5. Do this for each kind of clip, with Fill + key on and off.

Please report, for each clip: codec, format, Fill + key on/off, the
highest green stream count, and the "could decode about N streams" line.

## Milestone 1.4 (part 1): shows, pads and the rundown (any Mac)

No card needed: the program plays in a window. This replaces the 1.3
**Playback test**; the same counters are at the top of the **Show** tab.

1. On the **Show** tab, click **Settings…** and pick the format of your
   clips (e.g. **1080p59.94**). Turn on **Fill + key** for clips with
   transparency. The program preview goes black and the timecode runs.
2. **Pads:** click an empty pad and choose a clip. A clip that doesn't fit
   the format (size, rate, interlaced) shows in red under **Preflight**.
   Give a few pads clips on the **Background** layer and one or two on
   **Overlay** (fill + key clips are best there).
3. Click a background pad: it plays at once. Click another background pad
   while it plays: the picture should cut on one frame, with no black or
   frozen frame between. Click the playing pad: it restarts from the top.
4. Play an overlay pad over a background pad: it plays on top, and both
   are heard. Stopping the overlay shows the background again, still
   playing.
5. Right-click a playing pad for **Hold** (freeze and silence; **Resume**
   carries on) and **Stop**. Try **Stop Overlay**, **Fade All** and
   **Stop All** (Esc). Right-click → **Edit…** to set **At the end** to
   **Loop** or **Hold last frame**, and to set fades.
6. **Rundown:** right-click pads → **Add to Rundown**. The first line is
   in **standby** (it's preloaded). Press **Space** (or **GO**): it plays
   and standby moves to the next line. The start should be instant.
7. **Undo/redo** (⌘Z, ⇧⌘Z) after editing pads and the rundown.
8. **Save** the show, quit, reopen it: the pads, rundown and library come
   back. Moving the show and its clips to another folder together should
   still find the clips.
9. **Play log** tab: each pad you played is listed with its start time,
   timecode and length. The files are in
   `~/Library/Application Support/SportsTube/Play Logs`, one per UTC day.
10. **Library** tab: add clips; they're probed and listed with format and
    length. **Preflight** lists anything missing or in the wrong format.
11. Repeat with 2160p clips if you'll use 4K, and watch **late
    (skipped)** and **repeated** stay at 0.

Please report anything that looks or sounds wrong, especially any bump
when one pad replaces another, and the counters after a minute of play.
