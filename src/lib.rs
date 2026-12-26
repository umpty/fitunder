#![forbid(unsafe_code)]

//! Makes files fit under a size limit.
//!
//! [`cli`] reads the arguments and prints. For each file `fit` recognises the
//! content and hands it to the part that knows it. Every part returns a result
//! that is under the limit, or a problem, and `destination` puts the result in
//! its place.

mod bracket;
pub mod cli;
mod destination;
mod fit;
mod fitted;
mod interrupt;
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "steps, levels and code lengths are far below the limits of their types"
)]
mod jpeg;
mod kind;
mod limit;
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "sizes, times and rates are checked when they are read, and are small"
)]
mod media;
mod memory;
mod metadata;
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "sizes and densities are bounded when an image is chosen"
)]
mod pdf;
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "sides, colours and ratios are far below the limits of their types"
)]
mod picture;
mod problem;
mod program;
mod report;
mod source;
mod status;
mod text;
mod workspace;
