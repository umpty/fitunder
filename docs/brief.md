# Brief

| Field | Value |
|---|---|
| Size | tool |
| Blueprint | [cli.md](https://github.com/umpty/handbook/blob/main/blueprints/cli.md) |
| Stack | rust |
| Owner | ssl |

## Problem

Mail, chats and forms refuse a file over their limit, and nobody knows which settings make it fit. People guess a bit rate, export, look at the size and start again. What comes out is still too large, or much worse than the limit allows. It also still says where and when it was made.

## Users

Anybody with a file and a limit who is at home in a terminal, and scripts that send files on.

## Prior art

Run on the same clips, photos and documents, at the same limits. The scores are in [compare](../compare/README.md).

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| halfsize 0.3.0 | Used | One command, always under the limit here, brings HDR to ordinary colours | Video only. Picks the resolution from a table, whatever the content: 240 rows for a screen recording that keeps 762 here. Downloads its own ffmpeg | The name of the limit on the command line |
| ffmpeg4discord 0.5.1 | Used | Tries again until it fits | Video only. Keeps the resolution, so that small limits turn into blocks. Counts 10 MB as 10.49 million bytes | Trying again |
| Constrict | Read, its manual | Scales down for small targets | Video only, a graphical program for Linux | |
| The two pass recipe | Used | Known everywhere | Over the limit in 6 of 8 tries here. Keeps the resolution, colours of HDR and the location | The baseline to beat |
| fitfilesize | Used | Images and PDFs, lossless first | Twelve fixed steps, so up to a fifth of the limit stays unused. PDFs go through Ghostscript | Lossless first |
| filefit 1.3 | Read, its manual | Images, PDFs and office files | Turns the pages of a PDF into pictures when images alone are not enough | |
| jpegoptim 1.4.7, ImageMagick 6.9 | Used | Fast | Never reduce the size, so that small limits give blocks. Over the limit in 8 of 12 tries | |
| Ghostscript 10.0 | Used | Repacks fonts | Has presets and no target. Left a scanned PDF of 8.3 MB at 8.3 MB. Loses the structure that screen readers need | |

## What makes this one worth using

1. **It measures instead of guessing.** Pieces of the file are encoded in several sizes and paces, each is compared with the original, and the best one is taken. In the [comparison](../compare/README.md) every result scores higher than those of the other tools, by VMAF for video and SSIMULACRA2 for photos, also where theirs are over the limit.
2. **The limit is a promise.** A result is under the limit, strictly and in the smaller of the two meanings of MB, or there is no result and a message says why.
3. **One command for video, images, sound and PDF.** Images and PDFs need no other program, except HEIC outside macOS.
4. **It tells nothing about you.** Location, dates, device and names are left out unless asked for, also from every photo inside a PDF and every cover of a song. The output says what was there, and what could not be removed.

## Stack

Rust: it ships as one binary to people without a toolchain, computes with every pixel, and parses files from strangers ([stack.md](https://github.com/umpty/handbook/blob/main/stack.md), step 3). Python was ruled out by the last two.

## Scope

- One command: a limit and files.
- Video and animated GIF to H.264 and AAC, or AV1 and Opus with `--for web`. Sound to AAC or Opus.
- JPEG, PNG, WebP, TIFF, BMP, GIF, HEIC and AVIF images to JPEG or PNG.
- PDF, by its images. Text, drawings, links, forms and structure stay as they are.
- The limit of a whole mail with `--mail`, text and JSON output, pipes.

## Non goals

- Cutting, cropping, joining, and converting for another reason than size.
- Hitting a quality instead of a size.
- Results in high dynamic range, HEVC, WebP, AVIF or animated GIF.
- Archives and office documents.
- Encoders on graphics cards, which are fast and need more bits for the same quality.
- A graphical interface.

## Updates

One command installs and updates it on Linux, macOS and Windows, with the umpty installer or Homebrew. Nothing is stored between runs, so there is nothing to migrate.

## Budgets

On the reference machine, an Apple M4 Max.

| Budget | Target | Measured by |
|---|---|---|
| Start, 99th percentile of 200 runs of `--version` | under 50 ms | `benches/budgets.rs` |
| A photo of 12 megapixels under 1 MB, 8 threads | under 5 s and 1.5 GB of memory | `benches/budgets.rs` |

A video takes the time of ffmpeg: two passes, and before them samples that never hold more than 300 million pixels.

## Entry points

| Input | Defended against |
|---|---|
| Arguments | Parsed into types before a file is opened. Sizes that overflow and more than 256 threads are refused |
| File names | Any bytes. ffmpeg gets them as `file:` with the whole path, so that `-y`, `concat:a` and `http:x` are only names. Escaped in messages |
| File content | Recognised by its first bytes, never by its name. What is not on the list is refused |
| Media given to ffmpeg | The container is named to ffmpeg, so that no playlist or list of files is ever followed. Only the `file` protocol is allowed. Frames over 150 million pixels are refused. Environment variables that make ffmpeg write reports are removed. Its decoders are as safe as the ffmpeg that is installed |
| Images | Decoded in memory safe code, up to 300 million pixels and 65,535 per side |
| HEIC and AVIF | Copied to a name of our own and decoded by `sips` or `heif-dec`, which are as safe as the ones that are installed |
| PDFs | Parsed in memory safe code. Streams have limits on what they unpack to, forms on depth and number. Encrypted and signed documents are never changed |
| The original | Only read. Compared in size and time at the end, and a change ends the run |
| The place of the result | Never replaced without `--overwrite`, and never when it is the original by any name. A new file gets its name in one step |

Out of scope: a program that changes the original while keeping its size and time. What a camera hides in the coded pictures of a video that is copied. What a PDF tells in its text, in the names of those who commented, and in attached files: the output says so when there are comments or attachments.

## Files

- Everything unfinished is in a directory next to the result, named `.fitunder-` and a number. A signal removes it, and the next run in the same place removes what a killed one left. A lock in it tells whether its run is still alive.
- The result is synced and then gets its name by a hard link, which fails when something has that name. Where there are no hard links an empty file takes the name first.
- It gets the permissions of the original, and nothing else of it.
- Samples of a video take up to 450 MB in that directory for a while.

## Choices

- **10MB is ten million bytes.** Some services count 1,048,576 bytes as a megabyte and some do not say. Under the smaller one a file passes in both. `10MiB` means the larger one.
- **Structural similarity decides, on samples.** For six combinations of clip and bit rate, each encoded in up to five resolutions, it picked the one that VMAF also liked best, and every ffmpeg has it, while many are built without VMAF. Motion is not in its number, so fewer pictures per second have to win by a margin.
- **Fax and JPEG 2000 images in a PDF stay as they are.** A scan in black and white is hardly ever smaller as anything else, and there is no safe decoder for the other. When they stand in the way of the limit, the message says so.
- **What fits is only copied when it plays where it has to.** H.264 with AAC goes everywhere, AV1, VP9 and Opus to the web, and the rest is encoded like a file that is too large. Who names the ending that the original has gets a copy with everything in it, and a note that not every device plays it.
- **`--for web` is not the default.** Its results look much better at small sizes, but take many times as long, and Safari plays AV1 only on devices with a decoder for it.
- **Six channels stay when each gets the bits of stereo.** Below that they become stereo, which sounds better than six poor ones.
- **Covers are cleaned, not encoded.** A JPEG or PNG inside a video or sound loses EXIF, XMP, IPTC and text, and keeps every pixel. Only fonts are copied without a look inside. Any other picture or attachment is left out and named, because nobody knows what it tells.
- **An own JPEG encoder.** Coefficients are computed once and written in any quality, which makes the search fast. The good encoders in Rust are under licenses that a project under MIT cannot use, and the one that is not wrote broken files.
- **HDR through a table.** ffmpeg has four filters for it, each only in some builds. The table is made here and works in all of them.
- **PDFs without Ghostscript.** Changing only the images keeps everything else exactly, and a file from a stranger never reaches a PostScript interpreter.
- **Encrypted and signed PDFs are left alone.** A smaller one would have lost its protection or its signature, and nobody would notice until it matters.

## Deviations

- **No `--dry-run`.** The only change is one new file, and what is in it is only known after making it.

## Done

- Hundreds of combinations of file and limit give a result under the limit or a clear message.
- At equal limits the results beat the tools above on every clip and photo of the comparison.
- No result tells where, when, with what or by whom the original was made.
- Ctrl-C leaves nothing behind, and the original is the same after every run.
- Every option, exit code and JSON field is documented and tested.
