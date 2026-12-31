//! Pages of pixels as a PDF: for programs that draw their pages themselves, as those for
//! Windows do. It is told piece by piece, so that only one page is held at a time.

use alloc::{format, string::String, vec::Vec};

use crate::squeeze::squeezed;

/// The pieces of one document.
#[derive(Default)]
pub struct Pages {
    /// Where each object begins, from the first one on.
    places: Vec<usize>,
    told: usize,
    pages: usize,
}
/// What stands first: the catalog, and the list of pages, which is told at the end.
const FIRST: usize = 3;

impl Pages {
    pub fn is_empty(&self) -> bool {
        self.pages == 0
    }
    fn object(&mut self, number: usize, out: &mut Vec<u8>, text: &str, stream: Option<&[u8]>) {
        if self.places.len() < number {
            self.places.resize(number, 0);
        }
        self.places[number - 1] = self.told + out.len();
        out.extend_from_slice(format!("{number} 0 obj\n{text}\n").as_bytes());
        if let Some(stream) = stream {
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(stream);
            out.extend_from_slice(b"\nendstream\n");
        }
        out.extend_from_slice(b"endobj\n");
    }
    /// The next page: its size in points, and its pixels, 0xRRGGBB, in lines of `wide`.
    pub fn page(&mut self, size: (u32, u32), pixels: &[u32], wide: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if self.pages == 0 {
            // Bytes above 127, so that nobody takes it for a text.
            out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
        }
        let gray = pixels.iter().all(|pixel| {
            let [blue, green, red, _] = pixel.to_le_bytes();
            red == green && green == blue
        });
        let each = if gray { 1 } else { 3 };
        let mut bytes = Vec::with_capacity(pixels.len() * each);
        for pixel in pixels {
            let [blue, green, red, _] = pixel.to_le_bytes();
            bytes.extend_from_slice(&[red, green, blue][..each]);
        }
        let picture = squeezed(&bytes, wide * each);
        drop(bytes);
        let high = pixels.len() / wide.max(1);
        let number = FIRST + 3 * self.pages;
        let drawn = format!("q {} 0 0 {} 0 0 cm /P Do Q", size.0, size.1);
        self.object(number, &mut out, &format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {} {}]/Contents {} 0 R/Resources<</XObject<</P {} 0 R>>>>>>",
            size.0, size.1, number + 1, number + 2
        ), None);
        self.object(number + 1, &mut out, &format!("<</Length {}>>", drawn.len()), Some(drawn.as_bytes()));
        self.object(number + 2, &mut out, &format!(
            "<</Type/XObject/Subtype/Image/Width {wide}/Height {high}/ColorSpace/Device{}/BitsPerComponent 8/Filter/FlateDecode/Length {}>>",
            if gray { "Gray" } else { "RGB" }, picture.len()
        ), Some(&picture));
        self.pages += 1;
        self.told += out.len();
        out
    }
    /// What stands behind the last page.
    pub fn end(mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let pages: String = (0..self.pages).map(|page| format!("{} 0 R ", FIRST + 3 * page)).collect();
        self.object(1, &mut out, "<</Type/Catalog/Pages 2 0 R>>", None);
        self.object(2, &mut out, &format!("<</Type/Pages/Count {}/Kids[{pages}]>>", self.pages), None);
        let table = self.told + out.len();
        let count = self.places.len() + 1;
        let places: String = self.places.iter().map(|place| format!("{place:010} 00000 n \n")).collect();
        out.extend_from_slice(format!("xref\n0 {count}\n0000000000 65535 f \n{places}trailer\n<</Size {count}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n").as_bytes());
        out
    }
}
