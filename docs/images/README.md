# README screenshots

Taken with the app itself: each `sessions/*.json` sets up one view, and
`nitpix --session <file> --exit-after-frames <n> --screenshot-window <file.png>` saves the whole
window once the metrics are done. The session paths are relative, so the clips go next to them;
`just examples` encodes them there (a 4-second `mandelbrot` reference and its x264 CRF 38, x265
CRF 36 and SVT-AV1 CRF 52 encodes; git ignores them):

```sh
just examples
cd docs/images/sessions
nitpix --session hero.json --exit-after-frames 3600 --screenshot-window hero.png
nitpix --session scopes.json --scopes parade --exit-after-frames 1500 --screenshot-window scopes.png
```

The window was 1600×1150 for `hero` and `inspector` and 1600×1000 for the others. The images
are converted to WebP at quality 88 (`magick hero.png -quality 88 hero.webp`).
