//! g Ctrl-G: how many words, characters, and bytes the text or the selection has, and where
//! the cursor is among them. Vim's reference manual, editing.txt, word-count.
use crate::edit::Visual;
use crate::motion::{blank, next, Pos, Shape};

/// Words, characters, and bytes.
#[derive(Clone, Copy, Default)]
struct Count([usize; 3]);

impl Count {
    /// Count a part of a line, and the bytes after it that end the line.
    fn add(&mut self, text: &[u8], ending: usize) {
        let starts = text.iter().enumerate().filter(|&(at, b)| {
            let first = at == 0 || blank(&text[at - 1]);
            first && !blank(b)
        });
        self.0[0] += starts.count();
        // What combines with a character is none of its own.
        let steps = |&at: &usize| (at < text.len()).then(|| next(text, at));
        self.0[1] += std::iter::successors(Some(0), steps).count() - 1 + ending;
        self.0[2] += text.len() + ending;
    }
}

impl Visual {
    pub(crate) fn count_words(&self) -> String {
        let lines = self.editor.buffer.len();
        if lines == 0 {
            return "--No lines in buffer--".into();
        }
        let ending = match self.editor.value("fileformat") {
            b"dos" => 2,
            _ => 1,
        };
        let mut total = Count::default();
        let mut part = Count::default();
        let mut block = self.block();
        if let Some(block) = block.as_mut().filter(|_| self.selected_to_end) {
            block.right = usize::MAX;
        }
        let ends = self.anchor.map(|(anchor, shape)| {
            // Measured: the first character of a line counts when the selection ends there.
            let (from, end) = match anchor.max(self.pos) {
                end if end.col == 0 => (anchor.min(self.pos), end),
                _ => self.taken(anchor, shape),
            };
            (from, end, shape)
        });
        for row in 1..=lines {
            let line = self.line(row);
            total.add(line, ending);
            match (ends, block) {
                (None, _) if row < self.pos.row => part.add(line, ending),
                (None, _) if row == self.pos.row => {
                    // Up to the end of the character under the cursor.
                    let end = next(line, self.pos.col);
                    part.add(&line[..end], usize::from(end == self.pos.col));
                }
                (Some((from, end, _)), Some(block)) if (from.row..=end.row).contains(&row) => {
                    part.add(&line[self.block_part(row, block)], 0);
                }
                (Some((from, end, shape)), None) if (from.row..=end.row).contains(&row) => {
                    let whole = shape == Shape::Lines;
                    let start = if row == from.row && !whole {
                        from.col
                    } else {
                        0
                    };
                    // A selection can have the end of its last line.
                    let past = whole || row < end.row || end.col >= line.len();
                    let stop = if past {
                        line.len()
                    } else {
                        next(line, end.col)
                    };
                    part.add(&line[start..stop], if past { ending } else { 0 });
                }
                _ => {}
            }
        }
        let ([words, chars, bytes], [all_words, all_chars, all_bytes]) = (part.0, total.0);
        let wide = all_chars != all_bytes;
        let Some((from, end, _)) = ends else {
            let chars = match wide {
                true => format!("Char {chars} of {all_chars}; "),
                false => String::new(),
            };
            return format!(
                "Col {} of {}; Line {} of {lines}; Word {words} of {all_words}; {chars}Byte {bytes} of {all_bytes}",
                self.column_of(self.pos),
                self.columns_of(self.pos.row),
                self.pos.row,
            );
        };
        let columns = match block {
            Some(block) if block.right != usize::MAX => {
                format!("{} Cols; ", block.right + 1 - block.left)
            }
            _ => String::new(),
        };
        let chars = match wide {
            true => format!("{chars} of {all_chars} Chars; "),
            false => String::new(),
        };
        format!(
            "Selected {columns}{} of {lines} Lines; {words} of {all_words} Words; {chars}{bytes} of {all_bytes} Bytes",
            end.row + 1 - from.row,
        )
    }

    /// The byte of the cursor's line, and the column if it is another.
    fn column_of(&self, here: Pos) -> String {
        let column = self.cursor_column(&self.rows(), here) + 1;
        match (here.col + 1, self.line(here.row)) {
            (byte, line) if byte == column || line.is_empty() => byte.to_string(),
            (byte, _) => format!("{byte}-{column}"),
        }
    }

    /// The same for the end of the line.
    fn columns_of(&self, row: usize) -> String {
        let line = self.line(row);
        match (line.len(), self.rows().columns.width(line)) {
            (bytes, columns) if bytes == columns => bytes.to_string(),
            (bytes, columns) => format!("{bytes}-{columns}"),
        }
    }
}
