# App icon

`AppIcon.svg` is the source (a placeholder until there is a real design).
To regenerate the PNGs in `SportsTube/Assets.xcassets/AppIcon.appiconset`
after editing it, render it at 1024 × 1024 with a transparent background
and downscale to 16, 32, 64, 128, 256 and 512:

```sh
node scripts/render-icon.cjs
```
