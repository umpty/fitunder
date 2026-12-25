//! Turns results into text for people and JSON for programs.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fitted::Detail;
use crate::problem::Problem;
use crate::text::{escape, list, size};

/// One result in its place.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub(crate) input: PathBuf,
    /// None when it went to standard output.
    pub(crate) output: Option<PathBuf>,
    pub(crate) limit: u64,
    pub(crate) size: u64,
    pub(crate) original_size: u64,
    pub(crate) details: Vec<Detail>,
    pub(crate) removed: Vec<String>,
    pub(crate) left_out: Vec<String>,
    pub(crate) similarity: Option<f64>,
}

const NAME_WIDTH: usize = 8;

impl Outcome {
    pub(crate) fn text(&self) -> String {
        let output = self.output.as_ref().map_or("-".to_owned(), escape);
        let mut text = format!(
            "{output}  {}, was {}\n",
            size(self.size),
            size(self.original_size)
        );
        for detail in &self.details {
            let was = detail.was.as_ref();
            let was = was.map_or(String::new(), |was| format!(", was {was}"));
            line(&mut text, detail.name, &format!("{}{was}", detail.is));
        }
        if let Some(similarity) = self.similarity {
            line(
                &mut text,
                "quality",
                &format!("SSIM {}", rounded(similarity)),
            );
        }
        if !self.left_out.is_empty() {
            line(&mut text, "left out", &list(&self.left_out));
        }
        if !self.removed.is_empty() {
            line(&mut text, "removed", &list(&self.removed));
        }
        text
    }

    pub(crate) fn json(&self) -> String {
        let details = self.details.iter().map(|detail| JsonDetail {
            part: detail.name,
            is: &detail.is,
            was: detail.was.as_deref(),
        });
        encode(&JsonOutcome {
            input: self.input.to_string_lossy().into_owned(),
            output: self
                .output
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            limit: self.limit,
            size: self.size,
            original_size: self.original_size,
            details: details.collect(),
            removed: &self.removed,
            left_out: &self.left_out,
            ssim: self
                .similarity
                .map(rounded)
                .and_then(|text| text.parse().ok()),
        })
    }
}

/// The line that stands for a file without a result.
pub(crate) fn failure(input: &Path, problem: &Problem) -> String {
    encode(&JsonFailure {
        input: input.to_string_lossy().into_owned(),
        error: problem.to_string(),
        impossible: matches!(problem, Problem::Impossible { .. }),
    })
}

#[derive(Serialize)]
struct JsonOutcome<'a> {
    input: String,
    output: Option<String>,
    limit: u64,
    size: u64,
    original_size: u64,
    details: Vec<JsonDetail<'a>>,
    removed: &'a [String],
    left_out: &'a [String],
    ssim: Option<f64>,
}

#[derive(Serialize)]
struct JsonDetail<'a> {
    part: &'a str,
    is: &'a str,
    was: Option<&'a str>,
}

#[derive(Serialize)]
struct JsonFailure {
    input: String,
    error: String,
    impossible: bool,
}

fn encode(value: &impl Serialize) -> String {
    let mut text = serde_json::to_string(value).expect("text and numbers can always be written");
    text.push('\n');
    text
}

fn line(text: &mut String, name: &str, content: &str) {
    let _ = writeln!(text, "  {name:NAME_WIDTH$}  {content}");
}

/// Three decimals, rounded down: 1 means equal and nothing else does.
fn rounded(similarity: f64) -> String {
    let thousandths = (similarity * 1000.0).floor() / 1000.0;
    format!("{thousandths:.3}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome() -> Outcome {
        Outcome {
            input: "a.mov".into(),
            output: Some("a-under-10MB.mp4".into()),
            limit: 10_000_000,
            size: 9_912_345,
            original_size: 48_200_000,
            details: vec![Detail::new("video", "new".to_owned(), "old".to_owned())],
            removed: vec!["location".to_owned(), "date".to_owned()],
            left_out: vec!["subtitles".to_owned()],
            similarity: Some(0.9789),
        }
    }

    #[test]
    fn writes_text() {
        let expected = "\
a-under-10MB.mp4  9.91 MB, was 48.2 MB
  video     new, was old
  quality   SSIM 0.978
  left out  subtitles
  removed   location and date
";
        assert_eq!(outcome().text(), expected);
    }

    #[test]
    fn writes_json() {
        let expected = concat!(
            r#"{"input":"a.mov","output":"a-under-10MB.mp4","limit":10000000,"size":9912345,"#,
            r#""original_size":48200000,"details":[{"part":"video","is":"new","was":"old"}],"#,
            r#""removed":["location","date"],"left_out":["subtitles"],"ssim":0.978}"#,
            "\n"
        );
        assert_eq!(outcome().json(), expected);
    }
}
