# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- Rust through [rustup](https://rustup.rs); the toolchain is pinned in `rust-toolchain.toml`
- make
- ffmpeg with libx264 and libsvtav1, for the tests
- `make setup` installs the remaining tools

## Longer checks

- `make promise` encodes videos and sounds at hundreds of limits and fails when one result is over.
- `cargo bench` measures the budgets in [docs/brief.md](docs/brief.md).
- [compare](compare/README.md) scores the results against other programs.

## Deviations

- The modules that compute with pixels, coefficients and times allow numeric casts that lose precision, each once and with its reason in `src/lib.rs`. Such a cast stands in nearly every line there, and the values are bounded when they are read.
