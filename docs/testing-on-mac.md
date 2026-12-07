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

## Milestone 1.3 (part 1): playback in a window (any Mac)

No card needed. This checks that clips play smoothly and frame-accurately
before SDI output arrives.

1. Under **Playback test**, pick the format of your clips (e.g.
   **1080p59.94**). Turn on **Fill + key** for clips with transparency.
   Click **Open Output**. The picture is black and the timecode runs.
2. **Player 1:** click **Load Clip…** and pick a clip. A clip that
   doesn't fit the format (size, rate, interlaced) is refused with the
   reason.
3. Click **Play**. The clip should start at once and play smoothly to its
   end, with the audio meters moving if it has sound. Watch the counters
   line under the players: **late (skipped)** and **repeated** should stay
   at 0. Repeated frames mean decoding didn't keep up.
4. Try each button while it plays:
   - **Hold** freezes the picture and silences it; **Resume** carries on
     from the next frame.
   - **Play** again restarts from the top.
   - **Fade Out** fades picture and sound over a second, then goes black.
   - **Fade In** starts with a half-second fade.
   - **Stop** cuts to black.
5. Set **At end** to **Loop** and load again: it loops without a bump.
   Try **Hold last frame** too.
6. **Player 2** is on top of player 1. Load a clip on each, play player 1,
   then player 2: player 2 covers it. Stop player 2: player 1 shows again,
   still playing.
7. Repeat with a 2160p clip if you'll use 4K. The preview window is
   small; it's the counters that matter.

Please report anything that looks or sounds wrong, and the counters after
a minute of play at 1080p and at 2160p.
