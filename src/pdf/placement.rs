//! How large every image of a document is shown, which tells how many of its
//! pixels anybody can see.

use std::collections::{HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId};

/// A page or form with more drawing than this is not looked at.
const MOST_CONTENT: usize = 64 << 20;
/// Forms inside forms are followed this far.
const DEEPEST: usize = 12;
/// Forms are drawn this often in total, so that a few that draw each other many
/// times cannot keep the program busy.
const MOST_FORMS: usize = 20_000;
const POINTS_PER_INCH: f64 = 72.0;

/// Width and height in inches.
pub(super) type Inches = (f64, f64);

/// The part of a transformation that turns and scales.
#[derive(Debug, Clone, Copy)]
struct Matrix([f64; 4]);

impl Matrix {
    const PAGE: Self = Self([1.0, 0.0, 0.0, 1.0]);

    fn read(numbers: &[Object]) -> Option<Self> {
        let mut values = [0.0; 4];
        for (value, number) in values.iter_mut().zip(numbers.get(..6)?) {
            *value = number
                .as_float_f64()
                .ok()
                .filter(|value| value.is_finite())?;
        }
        Some(Self(values))
    }

    /// This transformation, followed by another.
    fn then(self, other: Self) -> Self {
        let row = |x: f64, y: f64| {
            let [a, b, c, d] = other.0;
            [x * a + y * c, x * b + y * d]
        };
        let [first, second] = [row(self.0[0], self.0[1]), row(self.0[2], self.0[3])];
        Self([first[0], first[1], second[0], second[1]])
    }

    /// The size of a unit square, which is what an image fills.
    fn inches(self) -> Inches {
        let [a, b, c, d] = self.0;
        (a.hypot(b) / POINTS_PER_INCH, c.hypot(d) / POINTS_PER_INCH)
    }
}

/// The largest size at which each image is drawn on any page.
pub(super) fn sizes(document: &Document) -> HashMap<ObjectId, Inches> {
    let mut walk = Walk {
        document,
        sizes: HashMap::new(),
        open: HashSet::new(),
        forms: 0,
    };
    for page in document.page_iter() {
        let Ok((own, inherited)) = document.get_page_resources(page) else {
            continue;
        };
        let inherited = inherited
            .iter()
            .filter_map(|&id| document.get_dictionary(id).ok());
        let resources: Vec<&Dictionary> = own.into_iter().chain(inherited).collect();
        if let Ok(content) = document.get_page_content_with_limit(page, MOST_CONTENT) {
            walk.content(&content, &resources, Matrix::PAGE, 0);
        }
    }
    walk.sizes
}

struct Walk<'a> {
    document: &'a Document,
    sizes: HashMap<ObjectId, Inches>,
    /// The forms that are being drawn, none of which may draw itself.
    open: HashSet<ObjectId>,
    forms: usize,
}

impl Walk<'_> {
    fn content(&mut self, content: &[u8], resources: &[&Dictionary], start: Matrix, depth: usize) {
        let Ok(content) = Content::decode(content) else {
            return;
        };
        let mut matrix = start;
        let mut saved = Vec::new();
        for operation in &content.operations {
            match operation.operator.as_str() {
                "q" => saved.push(matrix),
                "Q" => matrix = saved.pop().unwrap_or(start),
                "cm" => {
                    if let Some(change) = Matrix::read(&operation.operands) {
                        matrix = change.then(matrix);
                    }
                }
                "Do" => {
                    if let Some(Ok(name)) = operation.operands.first().map(Object::as_name) {
                        self.draw(name, resources, matrix, depth);
                    }
                }
                _ => {}
            }
        }
    }

    fn draw(&mut self, name: &[u8], resources: &[&Dictionary], matrix: Matrix, depth: usize) {
        let document = self.document;
        let found = resources.iter().find_map(|resources| {
            let objects = resources
                .get_deref(b"XObject", document)
                .ok()?
                .as_dict()
                .ok()?;
            objects.get(name).ok()?.as_reference().ok()
        });
        let Some((id, stream)) =
            found.and_then(|id| Some((id, document.get_object(id).ok()?.as_stream().ok()?)))
        else {
            return;
        };
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                let (width, height) = matrix.inches();
                let size = self.sizes.entry(id).or_insert((0.0, 0.0));
                *size = (size.0.max(width), size.1.max(height));
            }
            Ok(b"Form") if depth < DEEPEST && self.forms < MOST_FORMS && self.open.insert(id) => {
                self.forms += 1;
                let own = stream.dict.get_deref(b"Resources", document);
                let own = own.and_then(Object::as_dict).ok();
                let inner = own.map_or_else(|| resources.to_vec(), |own| vec![own]);
                let form = stream.dict.get_deref(b"Matrix", document);
                let form = form.and_then(Object::as_array).ok();
                let form = form.and_then(|numbers| Matrix::read(numbers));
                let start = form.map_or(matrix, |form| form.then(matrix));
                if let Ok(content) = stream.get_plain_content_with_limit(MOST_CONTENT) {
                    self.content(&content, &inner, start, depth + 1);
                }
                self.open.remove(&id);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transformations_follow_each_other() {
        let half = Matrix([0.5, 0.0, 0.0, 0.5]);
        let turned = Matrix([0.0, 144.0, -72.0, 0.0]);
        let (width, height) = turned.then(half).inches();
        assert!((width - 1.0).abs() < 1e-9 && (height - 0.5).abs() < 1e-9);
    }
}
