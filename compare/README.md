# Comparison

Every program got the same files and the same limits. The clips are cut from films under a Creative Commons license and a public test sequence, the photos are in the public domain, and the screen recording is of a page in this directory.

```sh
compare/clips /tmp/clips
compare/others /tmp/clips
compare/score /tmp/clips/film.mp4 /tmp/clips/others/film-*
```

The first two need Docker, and all of them ffmpeg, with libvmaf for the scores.

## Video

VMAF over all pictures, scaled to the size of the original, then that of the worst twentieth of the pictures. 100 is equal. The results of fitunder are H.264, like the others. A star marks a file over the limit.

| Clip | Limit | fitunder | fitunder `--for web` | halfsize 0.3.0 | ffmpeg4discord 0.5.1 | Two pass recipe |
|---|---|---|---|---|---|---|
| Film, 20 s | 2 MB | 89.2, 84.1 | 93.1, 90.5 | 84.7, 80.7 | 89.1, 83.0 * | 88.5, 82.7 * |
| Film, 20 s | 500 KB | 66.6, 56.1 | 84.6, 77.3 | 49.1, 38.0 | 46.2, 10.3 * | 22.9, 2.2 * |
| Animation, 60 fps, 20 s | 2.5 MB | 75.1, 59.5 | | 55.4, 46.0 | 69.5, 30.3 * | 66.7, 41.0 * |
| Animation, 60 fps, 20 s | 1 MB | 56.6, 40.6 | 70.9, 48.1 | 42.3, 27.1 | 30.7, 9.2 * | 24.5, 9.8 * |
| Talking heads, 60 fps, 10 s | 1 MB | 90.5, 88.9 | | 73.5, 71.4 | 87.5, 84.0 * | 86.9, 83.3 * |
| Talking heads, 60 fps, 10 s | 400 KB | 76.9, 73.0 | 85.5, 82.0 | 63.8, 60.0 | 61.1, 48.4 * | 58.3, 45.0 * |
| Screen recording, 16 s | 500 KB | 80.8, 68.4 | 89.3, 84.4 | 37.9, 31.2 | 58.8, 20.9 | 64.8, 43.7 |

A film in HDR from a phone has no score, because no metric compares it with an ordinary one. There fitunder and halfsize bring the colours over, and the recipe leaves them pale.

The recipe is the usual one, with the defaults of x264. fitunder uses a slower preset, and takes several times as long as the others: on a busy machine with 4 threads between 17 and 170 seconds for these clips, and with `--for web` between 32 and 80 seconds on a machine of 4 threads with nothing else to do.

## Photos

SSIMULACRA2, by the crate `fast-ssim2` 0.10, after scaling to the size of the original. 100 is equal, and results below 0 are bad.

| Photo | Limit | fitunder | fitfilesize | jpegoptim 1.4.7 | ImageMagick 6.9 |
|---|---|---|---|---|---|
| Sign, 12 megapixels | 1 MB | 55.2 | 46.3 | 41.2 * | 33.3 |
| Crowd, 20 megapixels | 1 MB | 58.0 | 54.8 | 29.5 * | 24.9 |
| Old print, 10 megapixels | 1 MB | 49.9 | 35.7 | 41.9 * | 38.1 |
| Sign | 200 KB | -15.2 | -28.3 | -62.8 * | -63.3 * |
| Crowd | 200 KB | -19.2 | -20.7 | -64.2 * | -64.2 * |
| Old print | 200 KB | -20.9 | -33.8 | -53.4 * | -64.2 |
