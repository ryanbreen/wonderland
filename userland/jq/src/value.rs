//! JSON values as the language has them. A value never changes while somebody else holds it, so
//! a copy costs a count, and one that nobody else holds is changed where it is.
use crate::number;
use crate::object::Object;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::rc::Rc;

/// The most bytes that fit into a value of their own.
const SHORT: usize = 22;

/// A few bytes of UTF-8, in the place of a pointer to them.
#[derive(Clone, Copy)]
pub struct Short {
    length: u8,
    bytes: [u8; SHORT],
}
impl Short {
    #[inline]
    fn new(text: &[u8]) -> Option<Self> {
        let mut bytes = [0; SHORT];
        bytes.get_mut(..text.len())?.copy_from_slice(text);
        let length = text.len() as u8;
        Some(Self { length, bytes })
    }
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.length)]
    }
    fn as_str(&self) -> &str {
        // Only the start of a text that is UTF-8 gets here.
        std::str::from_utf8(self.as_bytes()).unwrap_or_default()
    }
}

/// A string.
#[derive(Clone)]
pub enum Text {
    Short(Short),
    Fixed(Rc<str>),
    /// One with room at its end.
    Grown(Rc<String>),
}
impl Text {
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Short(short) => short.as_bytes(),
            Self::Fixed(text) => text.as_bytes(),
            Self::Grown(text) => text.as_bytes(),
        }
    }
    #[inline]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Short(short) => short.as_str(),
            Self::Fixed(text) => text,
            Self::Grown(text) => text,
        }
    }
    pub fn push(&mut self, more: &str) {
        let length = self.as_bytes().len() + more.len();
        if let Self::Short(short) = self {
            if length <= SHORT {
                let start = usize::from(short.length);
                short.bytes[start..length].copy_from_slice(more.as_bytes());
                short.length = length as u8;
                return;
            }
        }
        if let Self::Grown(text) = self {
            if let Some(text) = Rc::get_mut(text) {
                return text.push_str(more);
            }
        }
        let mut text = String::with_capacity(length * 2);
        text.push_str(self.as_str());
        text.push_str(more);
        *self = Self::Grown(text.into());
    }
}
impl From<&str> for Text {
    #[inline]
    fn from(text: &str) -> Self {
        match Short::new(text.as_bytes()) {
            Some(short) => Self::Short(short),
            None => Self::Fixed(text.into()),
        }
    }
}
impl From<String> for Text {
    fn from(text: String) -> Self {
        match Short::new(text.as_bytes()) {
            Some(short) => Self::Short(short),
            None => Self::Grown(text.into()),
        }
    }
}
/// Bytes that are UTF-8 but for some that become U+FFFD.
impl From<&[u8]> for Text {
    #[inline]
    fn from(bytes: &[u8]) -> Self {
        match std::str::from_utf8(bytes) {
            Ok(text) => text.into(),
            Err(_) => crate::utf8::lossy(bytes).into(),
        }
    }
}
impl PartialEq for Text {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

/// Some elements of a list that others can hold too, so that a slice takes no copy.
#[derive(Clone)]
pub struct Array {
    items: Rc<Vec<Value>>,
    from: u32,
    to: u32,
}
/// The most elements that an array has.
pub const MOST: usize = 0x1fff_ffff;
impl Array {
    #[inline]
    pub fn as_slice(&self) -> &[Value] {
        &self.items[self.from as usize..self.to as usize]
    }
    /// The elements, to change them. They are copied if anybody else has them.
    pub fn to_mut(&mut self) -> Tail<'_> {
        let whole = self.from == 0 && self.to as usize == self.items.len();
        if !whole || Rc::get_mut(&mut self.items).is_none() {
            let length = self.as_slice().len();
            let mut items = Vec::with_capacity(length + length / 2 + 1);
            items.extend_from_slice(self.as_slice());
            self.items = items.into();
            self.from = 0;
        }
        Tail(self)
    }
    /// The elements, to change them but not their count.
    pub fn unshared(&mut self) -> &mut [Value] {
        drop(self.to_mut());
        let items: &mut Vec<Value> = Rc::make_mut(&mut self.items);
        items
    }
    pub fn slice(&self, from: usize, to: usize) -> Self {
        let (from, to) = (from as u32, to as u32);
        Self { items: self.items.clone(), from: self.from + from, to: self.from + to }
    }
    /// The elements themselves, copied only if anybody else has them.
    pub fn into_vec(self) -> Vec<Value> {
        if self.from == 0 && self.to as usize == self.items.len() {
            return Rc::try_unwrap(self.items).unwrap_or_else(|items| items.to_vec());
        }
        self.as_slice().to_vec()
    }
    /// Whether nobody else has any of the elements.
    #[inline]
    pub fn is_alone(&self) -> bool {
        let whole = self.from == 0 && self.to as usize == self.items.len();
        whole && Rc::strong_count(&self.items) == 1
    }
    fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.items, &other.items) && self.from == other.from && self.to == other.to
    }
}
/// The elements of an array that is being changed, which knows their count again at the end.
pub struct Tail<'a>(&'a mut Array);
impl std::ops::Deref for Tail<'_> {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        &self.0.items
    }
}
impl std::ops::DerefMut for Tail<'_> {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        // Nobody else holds them, as to_mut has seen to it.
        Rc::make_mut(&mut self.0.items)
    }
}
impl Drop for Tail<'_> {
    fn drop(&mut self) {
        self.0.to = self.0.items.len() as u32;
    }
}
impl From<Vec<Value>> for Array {
    fn from(items: Vec<Value>) -> Self {
        let to = items.len() as u32;
        Self { items: items.into(), from: 0, to }
    }
}

#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    /// A number as it was written, in the form of [`number::canonical`]. Whole ones of up to 15
    /// digits are a [`Value::Number`], which has the same text.
    ShortNumber(Short),
    LongNumber(Rc<str>),
    // The three forms of a [`Text`], side by side so that a value takes 24 bytes.
    ShortText(Short),
    FixedText(Rc<str>),
    GrownText(Rc<String>),
    Array(Array),
    Object(Rc<Object>),
}
const _: () = assert!(size_of::<Value>() == 24);

impl From<Text> for Value {
    #[inline]
    fn from(text: Text) -> Self {
        match text {
            Text::Short(text) => Self::ShortText(text),
            Text::Fixed(text) => Self::FixedText(text),
            Text::Grown(text) => Self::GrownText(text),
        }
    }
}
impl From<&str> for Value {
    #[inline]
    fn from(text: &str) -> Self {
        Text::from(text).into()
    }
}
impl From<String> for Value {
    fn from(text: String) -> Self {
        Text::from(text).into()
    }
}
/// Bytes that are UTF-8 but for some that become U+FFFD.
impl From<&[u8]> for Value {
    #[inline]
    fn from(text: &[u8]) -> Self {
        Text::from(text).into()
    }
}
impl From<f64> for Value {
    fn from(number: f64) -> Self {
        Self::Number(number)
    }
}
impl From<usize> for Value {
    fn from(number: usize) -> Self {
        Self::Number(number as f64)
    }
}
impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Self {
        Self::Array(items.into())
    }
}
impl From<Object> for Value {
    fn from(object: Object) -> Self {
        Self::Object(object.into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::String => "string",
            Self::Array => "array",
            Self::Object => "object",
        }
    }
}

impl Value {
    /// A number from its canonical text.
    pub fn written(text: &str) -> Self {
        match Short::new(text.as_bytes()) {
            Some(short) => Self::ShortNumber(short),
            None => Self::LongNumber(text.into()),
        }
    }
    #[inline]
    pub fn kind(&self) -> Kind {
        match self {
            Self::Null => Kind::Null,
            Self::Bool(_) => Kind::Boolean,
            Self::Number(_) | Self::ShortNumber(_) | Self::LongNumber(_) => Kind::Number,
            Self::ShortText(_) | Self::FixedText(_) | Self::GrownText(_) => Kind::String,
            Self::Array(_) => Kind::Array,
            Self::Object(_) => Kind::Object,
        }
    }
    /// Everything but false and null.
    #[inline]
    pub fn is_true(&self) -> bool {
        !matches!(self, Self::Null | Self::Bool(false))
    }
    #[inline]
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::ShortNumber(text) => Some(number::parse(text.as_str())),
            Self::LongNumber(text) => Some(number::parse(text)),
            _ => None,
        }
    }
    /// The text of a number that is still as it was written.
    pub fn digits(&self) -> Option<&[u8]> {
        match self {
            Self::ShortNumber(text) => Some(text.as_bytes()),
            Self::LongNumber(text) => Some(text.as_bytes()),
            _ => None,
        }
    }
    #[inline]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::ShortText(text) => Some(text.as_str()),
            Self::FixedText(text) => Some(text),
            Self::GrownText(text) => Some(text),
            _ => None,
        }
    }
    #[inline]
    pub fn text_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::ShortText(text) => Some(text.as_bytes()),
            Self::FixedText(text) => Some(text.as_bytes()),
            Self::GrownText(text) => Some(text.as_bytes()),
            _ => None,
        }
    }
    pub fn into_text(self) -> Result<Text, Self> {
        match self {
            Self::ShortText(text) => Ok(Text::Short(text)),
            Self::FixedText(text) => Ok(Text::Fixed(text)),
            Self::GrownText(text) => Ok(Text::Grown(text)),
            other => Err(other),
        }
    }
    pub fn array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(array) => Some(array.as_slice()),
            _ => None,
        }
    }
    /// Whether this is not only equal but the same. Small values have no place of their own, so
    /// numbers and strings are never the same.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => a.is(b),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
    /// Whether a number can have been written. A whole one of up to 15 digits does not say.
    fn is_written(&self) -> bool {
        match self {
            Self::Number(number) => number.abs() < 1e15 && number.trunc() == *number,
            _ => self.digits().is_some(),
        }
    }
    /// The digits of a number: those that it was written with, or else the text of its double.
    fn exact(&self) -> Cow<'_, [u8]> {
        if let Some(digits) = self.digits() {
            return Cow::Borrowed(digits);
        }
        let mut text = Vec::new();
        if let Self::Number(number) = self {
            // No written number is as large as an infinite one.
            match number.is_infinite() {
                true if *number > 0.0 => text.extend_from_slice(b"1E+9999999999"),
                true => text.extend_from_slice(b"-1E+9999999999"),
                false => number::write(&mut text, *number),
            }
        }
        Cow::Owned(text)
    }
    /// The one order of all values, which everything that sorts goes by: null, false, true,
    /// numbers, strings, arrays, and objects. Numbers go by their doubles, and those with the same
    /// double by their digits, also if only one of them was written. So two values that are equal
    /// to a third one are equal.
    pub fn order(&self, other: &Self) -> Ordering {
        self.ordered(other, true)
    }
    /// The order of two values for an operator: the same, but a calculated number equals each
    /// written one that has its double.
    pub fn against(&self, other: &Self) -> Ordering {
        self.ordered(other, false)
    }
    fn ordered(&self, other: &Self, all: bool) -> Ordering {
        if let (Self::Number(a), Self::Number(b)) = (self, other) {
            return number::order(*a, *b);
        }
        if let (Some(a), Some(b)) = (self.text_bytes(), other.text_bytes()) {
            return a.cmp(b);
        }
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Array(a), Self::Array(b)) => {
                let (a, b) = (a.as_slice(), b.as_slice());
                let pairs = a.iter().zip(b).map(|(a, b)| a.ordered(b, all));
                let unequal = pairs.into_iter().find(|order| order.is_ne());
                unequal.unwrap_or_else(|| a.len().cmp(&b.len()))
            }
            (Self::Object(a), Self::Object(b)) => a.order(b, |a, b| a.ordered(b, all)),
            _ => match (self.number(), other.number()) {
                (Some(a), Some(b)) => match number::order(a, b) {
                    Ordering::Equal if all || self.is_written() && other.is_written() => {
                        number::order_digits(&self.exact(), &other.exact())
                    }
                    unequal => unequal,
                },
                _ => self.kind().cmp(&other.kind()),
            },
        }
    }
}
/// As `==` compares: nan is not equal to itself.
impl PartialEq for Value {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.text_bytes(), other.text_bytes()) {
            return a == b;
        }
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => a.as_slice() == b.as_slice(),
            (Self::Object(a), Self::Object(b)) => a == b,
            _ => match (self.number(), other.number()) {
                (Some(a), Some(b)) => a == b && self.against(other).is_eq(),
                _ => self.order(other).is_eq(),
            },
        }
    }
}

#[test]
fn there_is_one_order() {
    let written = |text: &str| number::canonical(text.as_bytes()).unwrap();
    let near = "9007199254740995 9007199254740996 9007199254740996.0 9007199254740997";
    let words = format!("{near} 0.5 0.50 0.50000000000000001 -0.0 1E-1000 1E+999 -1E+1000");
    let mut all: Vec<Value> = words.split(' ').map(written).collect();
    let made = [0.5, 0.0, 9007199254740996.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN];
    all.extend(made.map(Value::from));
    // Of any three values, each two have the order that the other two pairs ask for.
    for a in &all {
        for b in &all {
            assert_eq!(a.order(b), b.order(a).reverse());
            for c in &all {
                if a.order(b).is_le() && b.order(c).is_le() {
                    let equal = a.order(b).is_eq() && b.order(c).is_eq();
                    assert!(a.order(c).is_le() && a.order(c).is_eq() == equal);
                }
            }
        }
    }
    assert!(Value::from(0.5) == written("0.50"));
    assert!(Value::from(0.5).order(&written("0.50000000000000001")).is_lt());
    // An operator takes a calculated number for each one that is written near it.
    let (made, long) = (Value::from(9007199254740996.0), written("9007199254740997"));
    assert!(made == long && made.against(&long).is_eq() && made.order(&long).is_lt());
    assert!(written("9007199254740996") != long);
    assert!(Value::from(f64::INFINITY).order(&written("1E+999999999")).is_gt());
}
