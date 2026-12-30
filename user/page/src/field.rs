//! A line, or more, that a person writes in.
use alloc::string::String;

/// The most bytes of one.
pub const MOST: usize = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    /// Where the next letter goes, in bytes.
    at: usize,
    /// All of it is chosen: the next letter takes its place.
    pub all: bool,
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
        Self { text: text.into(), at: text.len(), all: false }
    }

    /// The same with all of it chosen.
    pub fn chosen(text: &str) -> Self {
        Self { all: !text.is_empty(), ..Self::new(text) }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn at(&self) -> usize {
        self.at
    }

    /// Write `text` here; whether anything changed.
    pub fn write(&mut self, text: &str) -> bool {
        if text.is_empty() || text.chars().any(|c| c.is_control() && c != '\n') {
            return false;
        }
        if self.all {
            *self = Self::default();
        }
        if self.text.len() + text.len() > MOST {
            return false;
        }
        self.text.insert_str(self.at, text);
        self.at += text.len();
        true
    }

    /// Whether anything is another way now.
    pub fn edit(&mut self, edit: Edit) -> bool {
        let (before, after) = self.text.split_at(self.at);
        let (left, right) = (before.chars().next_back().map_or(0, char::len_utf8), after.chars().next().map_or(0, char::len_utf8));
        let was = (self.at, self.text.len(), self.all);
        match edit {
            Edit::Back | Edit::Delete if self.all => *self = Self::default(),
            Edit::Back if left > 0 => {
                self.at -= left;
                self.text.remove(self.at);
            }
            Edit::Delete if right > 0 => {
                self.text.remove(self.at);
            }
            Edit::Left if self.all => self.at = 0,
            Edit::Right if self.all => self.at = self.text.len(),
            Edit::Left => self.at -= left,
            Edit::Right => self.at += right,
            Edit::Home => self.at = 0,
            Edit::End => self.at = self.text.len(),
            _ => {}
        }
        self.all = false;
        was != (self.at, self.text.len(), self.all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_of_every_size_are_written_and_taken_out() {
        let mut field = Field::new("aş");
        assert!(field.write("ğ漢"));
        assert!(field.edit(Edit::Left) && field.edit(Edit::Back));
        assert_eq!((field.text(), field.at()), ("aş漢", 3));
        assert!(field.edit(Edit::Delete) && !field.edit(Edit::Delete) && !field.edit(Edit::Right));
        assert!(field.edit(Edit::Home) && !field.edit(Edit::Left) && !field.edit(Edit::Back) && field.edit(Edit::End));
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
        assert!(field.edit(Edit::Left) && field.write("very "));
        assert_eq!(field.text(), "very old");
        let mut field = Field::chosen("old");
        assert!(field.edit(Edit::Back));
        assert_eq!((field.text(), field.all, Field::chosen("").all), ("", false, false));
    }
}
