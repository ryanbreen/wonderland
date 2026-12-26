//! How much of the stack of the host the engine uses. Rust cannot catch an overflow, so what
//! goes deeper as a script tells it to asks here first.

#[derive(Clone, Copy)]
pub struct Stack {
    start: usize,
    most: usize,
}
/// Where the stack is now, by the address of a variable on it.
#[inline(never)]
fn place() -> usize {
    let here = 0u8;
    std::ptr::from_ref(std::hint::black_box(&here)) as usize
}
impl Stack {
    /// Count from here on.
    pub fn new(most: usize) -> Self {
        Self {
            start: place(),
            most,
        }
    }
    pub fn restart(&mut self) {
        self.start = place();
    }
    /// Whether more is in use than the host allows.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.start.abs_diff(place()) > self.most
    }
}
