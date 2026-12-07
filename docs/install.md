# Installing SportsTube

**Requirements:** macOS 14.2 (Sonoma) or later, Apple Silicon or Intel.
For SDI output (from milestone 1.3): a DeckLink card (the DeckLink 8K Pro
in a Thunderbolt PCIe enclosure) and Blackmagic's Desktop Video drivers.

1. Download `SportsTube-<version>.dmg` (from the release, or from a CI
   run's **SportsTube-macOS** artifact, which is a zip containing the
   disk image).
2. Open the disk image and drag **SportsTube** onto **Applications**.
3. Open it from Applications. The first time, macOS says it can't verify
   the app, because it isn't notarized yet (that needs an Apple Developer
   account). Click **Done**, open **System Settings → Privacy &
   Security**, scroll down and click **Open Anyway** next to SportsTube,
   and confirm. If that button doesn't appear, run this in Terminal:

   ```sh
   xattr -dr com.apple.quarantine "/Applications/SportsTube.app"
   ```

4. If macOS asks whether SportsTube may find devices on your local
   network, click **Allow**. The phone remote, OSC and other SportsTube
   Macs need it. If you clicked Don't Allow, change it in **System
   Settings → Privacy & Security → Local Network**.

Steps 3 and 4 are needed once per new version.

See `docs/testing-on-mac.md` for what to try.

## Making a release

Push a version tag; CI builds, tests and publishes the disk image as a
GitHub Release (a tag with a suffix, like `v0.2.0-beta.1`, is marked as a
pre-release):

```sh
git tag v0.1.0
git push origin v0.1.0
```

Or on GitHub: **Releases → Draft a new release → Choose a tag**, type
`v0.1.0`, **Create new tag on publish**, pick the branch to release, and
publish. CI then attaches the disk image to that release about ten
minutes later.
