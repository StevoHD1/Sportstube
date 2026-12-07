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
