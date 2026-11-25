# README screenshots

Taken with the app itself: each `sessions/*.json` sets up one view, and
`nitpix --session <file> --exit-after-frames <n> --screenshot-window <file.png>` saves the whole
window once the metrics are done. The session paths are relative, so the clips go next to them:

```sh
cd docs/images/sessions
ffmpeg -f lavfi -i "mandelbrot=size=1920x1080:rate=30" -t 4 -pix_fmt yuv420p -c:v libx264 -crf 8 -preset slow reference.mp4
ffmpeg -i reference.mp4 -c:v libx264 -crf 38 x264_crf38.mp4
ffmpeg -i reference.mp4 -c:v libx265 -crf 36 x265_crf36.mp4
ffmpeg -i reference.mp4 -c:v libsvtav1 -crf 52 av1_crf52.mp4
nitpix --session hero.json --exit-after-frames 3600 --screenshot-window hero.png
nitpix --session scopes.json --scopes parade --exit-after-frames 1500 --screenshot-window scopes.png
```

The window was 1600×1150 for `hero` and `inspector` and 1600×1000 for the others. The images
are converted to WebP at quality 88 (`magick hero.png -quality 88 hero.webp`). Don't commit the clips.
