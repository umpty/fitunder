<img src=".github/logo.svg" width="72" height="72" alt="">

# fitunder

Makes a video, image, audio file or PDF fit under a size limit, with the best quality that fits.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- fitunder
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name fitunder
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/fitunder` and `brew upgrade`.

Images and PDFs need nothing else, except HEIC and AVIF photos on Linux and Windows, which need `heif-dec` of [libheif](https://github.com/strukturag/libheif). Video and audio are encoded by [ffmpeg](https://ffmpeg.org), version 5.1 or later: `brew install ffmpeg`, `sudo apt install ffmpeg` or `winget install ffmpeg`.

## Usage

```sh
fitunder 2MB phone.mov
```

```
phone-under-2MB.mp4  1.95 MB, was 14.3 MB
  video     H.264 762x1354, 24 fps, was HEVC HDR 1080x1920, 24 fps
  audio     AAC 148 kbit/s, stereo, was AAC 192 kbit/s, stereo
  quality   SSIM 0.976
  removed   location, date and device
```

The original is never changed, and no file is ever replaced unless `--overwrite` says so. When a file cannot get under the limit there is no result, and a message says why.

```sh
fitunder 500KB photo.jpg screenshot.png
fitunder 2MB scan.pdf
fitunder 25MB --mail clip.mov
fitunder 10MB --for web --output small.mp4 clip.mov
fitunder 10MB --json clip.mov
```

`fitunder --help` describes every option, the JSON output and the exit codes. `fitunder --completions <shell>` prints a completion script and `fitunder --man` the manual page.

### What it does

- Pieces of a video are encoded in several sizes and picture rates, and the version closest to the original is made. Photos and the images in a PDF are searched the same way.
- `10MB` is ten million bytes, the smaller of the two meanings, and `10MiB` the larger. The result is always smaller than that.
- Location, dates, device, author and descriptions are left out, also from the photos in a PDF and the cover images of video and sound. The output says what was there, and what could not be removed. `--keep-metadata` keeps them.
- Phone videos stay upright, and HDR becomes ordinary colours that every screen shows.
- Video and sound that fit already are copied without loss, with chapters and languages, when they play everywhere. A video in MKV becomes MP4, which has no place for its subtitles and fonts, and the output says so. Otherwise they are encoded, unless `--output` names the kind of file they are.
- Results are H.264 and AAC, which play nearly everywhere. `--for web` makes AV1 and Opus, which look better at small sizes. Chrome, Edge and Firefox play them, Safari only on devices with a decoder for AV1, from the iPhone 15 Pro and the M3 on.
- `--mail` counts the limit for the whole message, in which an attachment takes 37 percent more.
- Text, links and structure of a PDF stay as they are. Signed and encrypted ones are never changed.
- Files are told by their content, and ffmpeg can open nothing but the file it is given.

### Quality

At the same limit, on seven combinations of clip and limit, by VMAF, where 100 is equal to the original:

| | fitunder | halfsize 0.3 | ffmpeg4discord 0.5 | Two pass recipe |
|---|---|---|---|---|
| Film, 20 s in 500 KB | 67 | 49 | 46 | 23 |
| Talking heads, 10 s in 400 KB | 77 | 64 | 61 | 58 |
| Screen recording, 16 s in 500 KB | 81 | 38 | 59 | 65 |

It takes longer: a minute or two for these clips with 4 threads. `--for web` takes 2 to 5 times as long as the clip plays on an idle machine with 4 threads, and up to 10 times for 1080p with 2 threads. All results, photos too, and how to repeat them are in [compare](compare/README.md).

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
