//! What dialog and whiptail share: the cells of a screen with boxes on it, the terminal while
//! they are there, text that is fit for them, and a line that is edited.
#![forbid(unsafe_code)]
pub mod feed;
pub mod field;
pub mod grid;
mod stage;
pub mod text;

pub use bu_screen::{InputMode, Key};
pub use field::Field;
pub use grid::{Area, Grid, Style};
pub use stage::{has_colors, Got, Stage, Wishes};
