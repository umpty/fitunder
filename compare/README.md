# Comparison

Every program got the same files and the same limits. The clips are cut from films under a Creative Commons license and a public test sequence, the photos are in the public domain, and the screen recording is of a page in this directory.

```sh
compare/clips /tmp/clips
compare/others /tmp/clips
compare/score /tmp/clips/film.mp4 /tmp/clips/others/film-*
```

The first two need Docker, and all of them ffmpeg, with libvmaf for the scores.
