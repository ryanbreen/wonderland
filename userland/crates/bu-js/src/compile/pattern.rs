//! Destructuring: a value to the names and members of a pattern.
use super::{expr::Dest, *};

/// Where one element of a pattern goes.
enum To1<'a> {
    Init(Name),
    Dest(Dest),
    Pattern(&'a Pat),
}

impl Compiler<'_> {
    /// Take the value in a register apart. With `init`, the names get their first value.
    pub(super) fn pattern(&mut self, pat: &Pat, r: R, init: bool) -> Out {
        let mark = self.f.next;
        match pat {
            Pat::Name(name, pos) => {
                self.at(*pos);
                if init {
                    self.init(*name, r);
                } else {
                    self.write(*name, r);
                }
            }
            Pat::Expr(_) => {
                let dest = self.reference(pat, &[])?;
                self.store(dest, r);
            }
            Pat::Array(elems, rest, pos) => {
                self.array_pattern(elems, rest.as_deref(), *pos, r, init)?
            }
            Pat::Object(props, rest, pos) => {
                self.object_pattern(props, rest.as_deref(), *pos, r, init)?
            }
        }
        self.f.next = mark;
        Ok(())
    }
    /// The place that an element goes to is known before its value is read.
    fn place<'a>(&mut self, pat: &'a Pat, init: bool) -> Out<To1<'a>> {
        Ok(match pat {
            Pat::Name(name, _) if init => To1::Init(*name),
            Pat::Name(..) | Pat::Expr(_) => To1::Dest(self.reference(pat, &[])?),
            _ => To1::Pattern(pat),
        })
    }
    /// The default of an element, and then its value where it belongs.
    fn put(&mut self, to: To1, elem: Option<&PatElem>, r: R, init: bool) -> Out {
        if let Some(PatElem {
            pat,
            default: Some(e),
        }) = elem
        {
            let skip = self.emit(Op::JNotUndef(r, 0));
            match pat {
                Pat::Name(name, _) => self.named(e, r, *name)?,
                _ => self.expr(e, r)?,
            }
            self.land([skip]);
        }
        match to {
            To1::Init(name) => self.init(name, r),
            To1::Dest(dest) => self.store(dest, r),
            To1::Pattern(pat) => self.pattern(pat, r, init)?,
        }
        Ok(())
    }
    fn array_pattern(
        &mut self,
        elems: &[Option<PatElem>],
        rest: Option<&Pat>,
        pos: u32,
        r: R,
        init: bool,
    ) -> Out {
        let it = self.temps(3);
        self.at(pos);
        self.emit(Op::GetIter(it, r));
        let error = self.temps(2);
        let region = self.f.regions.len();
        self.protect(error);
        self.f.targets.push(Target::Iter { iter: it, region });
        for elem in elems {
            let mark = self.f.next;
            match elem {
                None => {
                    let v = self.temp();
                    self.at(pos);
                    self.emit(Op::IterRead(v, it));
                }
                Some(elem) => {
                    let to = self.place(&elem.pat, init)?;
                    let v = self.temp();
                    self.at(pos);
                    self.emit(Op::IterRead(v, it));
                    self.put(to, Some(elem), v, init)?;
                }
            }
            self.f.next = mark;
        }
        if let Some(rest) = rest {
            let to = self.place(rest, init)?;
            let v = self.temp();
            self.at(pos);
            self.emit(Op::IterRest(v, it));
            self.put(to, None, v, init)?;
        }
        self.f.targets.pop();
        let region = self.unprotect();
        self.at(pos);
        self.emit(Op::IterClose(it));
        let end = self.emit(Op::Jmp(0));
        self.handle(region);
        self.emit(Op::IterCloseQuiet(it));
        self.emit(Op::Throw(error));
        self.land([end]);
        Ok(())
    }
    fn object_pattern(
        &mut self,
        props: &[(PropKey, PatElem)],
        rest: Option<&Pat>,
        pos: u32,
        r: R,
        init: bool,
    ) -> Out {
        self.at(pos);
        self.emit(Op::CheckObject(r));
        // The object of the rest, and after it the names that it does not get.
        let kept = rest.map(|_| self.temps(props.len() as u32 + 1));
        for (i, (key, elem)) in props.iter().enumerate() {
            let mark = self.f.next;
            let k = match (key, kept) {
                (PropKey::Name(_), None) => None,
                _ => Some(self.key(key)?),
            };
            if let (Some(kept), Some(k)) = (kept, k) {
                self.move_to(kept + 1 + i as R, k);
            }
            let to = self.place(&elem.pat, init)?;
            let v = self.temp();
            self.at(pos);
            match (key, k) {
                (PropKey::Name(name), _) => {
                    let ic = self.ic(*name);
                    self.emit(Op::GetProp(v, r, ic));
                }
                (_, Some(k)) => {
                    self.emit(Op::GetElem(v, r, k));
                }
                _ => {}
            }
            self.put(to, Some(elem), v, init)?;
            self.f.next = mark;
        }
        if let (Some(rest), Some(kept)) = (rest, kept) {
            let to = self.place(rest, init)?;
            self.at(pos);
            self.emit(Op::NewObject(kept));
            self.emit(Op::CopyProps(kept, r, props.len() as u16));
            self.put(to, None, kept, init)?;
        }
        Ok(())
    }
}
