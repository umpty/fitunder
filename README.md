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
fitunder 10MB clip.mov
```

```
clip-under-10MB.mp4  9.84 MB, was 48.2 MB
  video     H.264 1612x908, 30 fps, was HEVC HDR 3840x2160, 60 fps
  audio     AAC 148 kbit/s, stereo, was AAC 192 kbit/s, stereo
  quality   SSIM 0.976
  removed   location, date and device
```

The original is never changed, and no file is ever replaced unless `--overwrite` says so. When a file cannot get under the limit, there is no result, and a message says why.

```sh
fitunder 500KB photo.jpg screenshot.png
fitunder 2MB scan.pdf
fitunder 25MB --mail clip.mov
fitunder 10MB --for web --output small.mp4 clip.mov
fitunder 10MB --json *.mov
```

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
