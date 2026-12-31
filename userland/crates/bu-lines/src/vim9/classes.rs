//! Classes, interfaces, and enums: Vim's reference manual, vim9class.txt.
use super::{
    code::{Def, Slot},
    types::Type,
};
use crate::value::Value;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Class,
    Abstract,
    Interface,
    Enum,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Access {
    /// Anyone can write it, or only read it, or only its class sees it.
    Public,
    Read,
    Own,
}

/// A variable that each object has.
#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub name: Vec<u8>,
    pub kind: Type,
    pub access: Access,
    /// Whether only the method that makes an object gives it a value.
    pub fixed: bool,
    pub first: Option<First>,
}
impl Field {
    /// The first value, where that is one that all objects can have as it is.
    pub fn plain(&self) -> Option<&Value> {
        let Some(First::Value(first)) = &self.first else {
            return None;
        };
        let fits = matches!(
            (&self.kind, first),
            (Type::Number, Value::Number(_)) | (Type::Object(_), Value::Object(None))
        );
        fits.then_some(first)
    }
    /// Whether a method of the script gives the first value.
    pub fn runs(&self) -> bool {
        matches!(self.first, Some(First::Code(_)))
    }
}
/// What a variable of an object has at the start.
#[derive(Clone, Debug)]
pub(crate) enum First {
    Value(Value),
    /// A method that has it, which sees those that are there already.
    Code(Rc<Def>),
}
/// A variable of the class itself.
#[derive(Clone, Debug)]
pub(crate) struct Static {
    pub name: Vec<u8>,
    pub kind: Type,
    pub access: Access,
    pub fixed: bool,
    pub slot: Slot,
}
#[derive(Clone, Debug)]
pub(crate) struct Method {
    pub name: Vec<u8>,
    pub def: Rc<Def>,
    /// Whether another class has to give it its commands.
    pub open: bool,
}

#[derive(Debug)]
pub(crate) struct Class {
    pub name: Vec<u8>,
    pub shape: Cell<Shape>,
    pub parent: OnceCell<Rc<Class>>,
    pub interfaces: RefCell<Vec<Rc<Class>>>,
    /// Those of the class above come first, so that each has the same place in both.
    /// Each new object looks at them while methods run.
    pub fields: RefCell<Rc<Vec<Field>>>,
    pub methods: RefCell<Vec<Method>>,
    pub statics: RefCell<Vec<Static>>,
    pub functions: RefCell<Vec<Method>>,
    /// Those that make an object: new() and the ones whose names start with new.
    pub makers: RefCell<Vec<Method>>,
    /// The values of an enum.
    pub values: RefCell<Vec<(Vec<u8>, Slot)>>,
}
impl Class {
    pub fn new(name: &[u8], shape: Shape) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_vec(),
            shape: Cell::new(shape),
            parent: OnceCell::new(),
            interfaces: RefCell::default(),
            fields: RefCell::default(),
            methods: RefCell::default(),
            statics: RefCell::default(),
            functions: RefCell::default(),
            makers: RefCell::default(),
            values: RefCell::default(),
        })
    }
    /// Whether it is another class, extends that, or implements it.
    pub fn is_a(self: &Rc<Self>, other: &Rc<Class>) -> bool {
        let mut class = Some(self);
        while let Some(here) = class {
            if Rc::ptr_eq(here, other) || here.interfaces.borrow().iter().any(|own| own.is_a(other))
            {
                return true;
            }
            class = here.parent.get();
        }
        false
    }
    pub fn common(self: &Rc<Self>, other: &Rc<Class>) -> Option<Rc<Class>> {
        let mut class = Some(self);
        while let Some(here) = class {
            if other.is_a(here) {
                return Some(here.clone());
            }
            class = here.parent.get();
        }
        None
    }
    pub fn field(&self, name: &[u8]) -> Option<(usize, Field)> {
        let fields = self.fields.borrow();
        let at = fields.iter().position(|field| field.name == name)?;
        Some((at, fields[at].clone()))
    }
    pub fn method(&self, name: &[u8]) -> Option<(usize, Method)> {
        let methods = self.methods.borrow();
        let at = methods.iter().position(|method| method.name == name)?;
        Some((at, methods[at].clone()))
    }
    /// A variable of the class or of one above it.
    pub fn shared(&self, name: &[u8]) -> Option<Static> {
        let statics = self.statics.borrow();
        statics.iter().find(|own| own.name == name).cloned()
    }
    pub fn function(&self, name: &[u8]) -> Option<Method> {
        let all = self.functions.borrow();
        all.iter().find(|own| own.name == name).cloned()
    }
    pub fn maker(&self, name: &[u8]) -> Option<Method> {
        let all = self.makers.borrow();
        all.iter().find(|own| own.name == name).cloned()
    }
    pub fn is_enum(&self) -> bool {
        self.shape.get() == Shape::Enum
    }
}

/// An object of a class.
#[derive(Debug)]
pub(crate) struct Object {
    pub class: Rc<Class>,
    pub fields: RefCell<Vec<Value>>,
    /// Whether `cycles` looks after it.
    pub known: Cell<bool>,
    /// Whether the method that makes it still runs.
    pub young: Cell<bool>,
}
impl Object {
    pub fn new(class: &Rc<Class>, fields: Vec<Value>) -> Rc<Self> {
        Rc::new(Self {
            class: class.clone(),
            fields: RefCell::new(fields),
            known: Cell::new(false),
            young: Cell::new(true),
        })
    }
    /// Give a variable another value, and let `cycles` look after the object if it can hold
    /// itself now. A new one can't, as long as nothing has it but the `own` holders of those
    /// that make it: no value has the object in it then.
    pub fn put(self: &Rc<Self>, at: usize, value: Value, own: usize) -> Value {
        let alone = self.young.get() && Rc::strong_count(self) <= own;
        if value.holds() && !alone && !self.known.replace(true) {
            crate::cycles::know(crate::cycles::Known::Object(Rc::downgrade(self)));
        }
        std::mem::replace(&mut self.fields.borrow_mut()[at], value)
    }
}
/// One can hold the next a million deep, which `Shared` lets go one by one.
impl Drop for Object {
    fn drop(&mut self) {
        let fields = self.fields.take();
        if fields.iter().any(Value::holds) {
            drop(crate::value::List::new(fields));
        }
    }
}
