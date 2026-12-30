//! A line, or more, that a person writes in.
use alloc::string::String;
use core::ops::Range;

/// The most bytes of one.
pub const MOST: usize = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    /// Where the next letter goes, in bytes.
    at: usize,
    /// Where what is chosen begins or ends; `at` is its other end.
    from: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Back,
    Delete,
    Left,
    Right,
    Home,
    End,
}

impl Field {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), at: text.len(), from: text.len() }
    }

    /// The same with all of it chosen.
    pub fn chosen(text: &str) -> Self {
        Self { from: 0, ..Self::new(text) }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn at(&self) -> usize {
        self.at
    }

    /// Choose all of it.
    pub fn all(&mut self) {
        (self.from, self.at) = (0, self.text.len());
    }

    /// Which part is chosen: the next letter takes its place.
    pub fn part(&self) -> Range<usize> {
        self.from.min(self.at)..self.from.max(self.at)
    }

    /// What is chosen.
    pub fn words(&self) -> &str {
        &self.text[self.part()]
    }

    /// Take what is chosen out; whether there was any.
    pub fn cut(&mut self) -> bool {
        let part = self.part();
        (self.at, self.from) = (part.start, part.start);
        self.text.replace_range(part.clone(), "");
        !part.is_empty()
    }

    /// Write `text` here; whether anything changed.
    pub fn write(&mut self, text: &str) -> bool {
        if text.is_empty() || text.chars().any(|c| c.is_control() && c != '\n') {
            return false;
        }
        if self.text.len() - self.part().len() + text.len() > MOST {
            return false;
        }
        self.cut();
        self.text.insert_str(self.at, text);
        self.at += text.len();
        self.from = self.at;
        true
    }

    /// Whether anything is another way now. With `choose` what is passed over
    /// is chosen.
    pub fn edit(&mut self, edit: Edit, choose: bool) -> bool {
        let part = self.part();
        let was = (self.at, self.from, self.text.len());
        let (before, after) = self.text.split_at(self.at);
        let (left, right) = (before.chars().next_back().map_or(0, char::len_utf8), after.chars().next().map_or(0, char::len_utf8));
        let stays = !part.is_empty() && !choose;
        match edit {
            Edit::Back | Edit::Delete if !part.is_empty() => {
                self.cut();
            }
            Edit::Back => {
                self.at -= left;
                self.text.replace_range(self.at..self.at + left, "");
            }
            Edit::Delete => self.text.replace_range(self.at..self.at + right, ""),
            Edit::Left if stays => self.at = part.start,
            Edit::Right if stays => self.at = part.end,
            Edit::Left => self.at -= left,
            Edit::Right => self.at += right,
            Edit::Home => self.at = 0,
            Edit::End => self.at = self.text.len(),
        }
        if !choose || matches!(edit, Edit::Back | Edit::Delete) {
            self.from = self.at;
        }
        was != (self.at, self.from, self.text.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_of_every_size_are_written_and_taken_out() {
        let mut field = Field::new("aş");
        assert!(field.write("ğ漢"));
        assert!(field.edit(Edit::Left, false) && field.edit(Edit::Back, false));
        assert_eq!((field.text(), field.at()), ("aş漢", 3));
        assert!(field.edit(Edit::Delete, false) && !field.edit(Edit::Delete, false) && !field.edit(Edit::Right, false));
        assert!(field.edit(Edit::Home, false) && !field.edit(Edit::Left, false) && !field.edit(Edit::Back, false) && field.edit(Edit::End, false));
        assert!(!field.write("\x1b") && !field.write(""));
        assert_eq!(field.text(), "aş");
        assert!(!field.write(&"x".repeat(MOST)));
    }

    #[test]
    fn what_is_chosen_is_written_over() {
        let mut field = Field::chosen("old");
        assert!(field.write("n") && field.write("ew"));
        assert_eq!(field.text(), "new");
        let mut field = Field::chosen("old");
        assert!(field.edit(Edit::Left, false) && field.write("very "));
        assert_eq!(field.text(), "very old");
        let mut field = Field::chosen("old");
        assert!(field.edit(Edit::Back, false));
        assert_eq!((field.text(), field.words()), ("", ""));
        assert!(!field.edit(Edit::Back, true));
        // As much as there was fits in its place, and what does not changes nothing.
        let mut field = Field::chosen(&"x".repeat(MOST));
        assert!(!field.write(&"y".repeat(MOST + 1)) && field.words().len() == MOST && field.write(&"y".repeat(MOST)));
    }

    #[test]
    fn a_part_is_chosen_with_the_keys() {
        let mut field = Field::new("aşb");
        assert!(field.edit(Edit::Left, true) && field.edit(Edit::Left, true));
        assert_eq!((field.words(), field.part(), field.at()), ("şb", 1..4, 1));
        assert!(field.edit(Edit::Right, false));
        assert_eq!((field.words(), field.at()), ("", 4));
        assert!(field.edit(Edit::Home, true) && field.edit(Edit::Right, true));
        assert!(field.cut() && !field.cut());
        assert_eq!(field.text(), "a");
        field.all();
        assert_eq!(field.words(), "a");
        assert!(field.edit(Edit::Delete, true) && field.words().is_empty() && field.text().is_empty());
    }
}
