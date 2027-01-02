//! What the functions of the editor take and give, as Vim9 script checks it: Vim's reference
//! manual, vim9.txt, "Type checking", and builtin.txt.
use super::{
    code::{Expr, Found, Free},
    compile::Compiler,
    expressions::{mismatch, Typed},
    table::FUNCTIONS,
    types::{Fit, Signature, Type},
};
use crate::{functions::WHOLE, value::Special, value::Value, Editor, Result};
use std::rc::Rc;

/// The letters for the arguments of a function, and the name of what it gives.
fn row(name: &str) -> Option<(&'static str, &'static str)> {
    let at = FUNCTIONS
        .binary_search_by(|(known, ..)| (*known).cmp(name))
        .ok()?;
    let (_, kinds, back) = FUNCTIONS[at];
    Some((kinds, back))
}
/// Whether a function gives a number that may go where a bool is wanted.
pub(super) fn is_truth(name: &str) -> bool {
    row(name).is_some_and(|(_, back)| back == "truth")
}
/// What a call of a function needs to know of it.
pub(super) fn found(name: &str) -> Found {
    Found {
        kinds: row(name).map(|(kinds, _)| kinds),
        known: crate::known::known(name.as_bytes()),
        free: Free::Never,
    }
}
fn named(back: &str) -> Type {
    match back {
        "number" | "truth" => Type::Number,
        "string" => Type::Text,
        "bool" => Type::Bool,
        "float" => Type::Float,
        "blob" => Type::Blob,
        "void" => Type::Void,
        "special" => Type::Null,
        "job" => Type::Job,
        "channel" => Type::Channel,
        "func" => Type::function(),
        other => {
            let item = |start: &str| other.strip_prefix(start)?.strip_suffix('>').map(named);
            match (item("list<"), item("dict<")) {
                (Some(kind), _) => Type::list(kind),
                (_, Some(kind)) => Type::dict(kind),
                _ => Type::Any,
            }
        }
    }
}
/// The types that a letter stands for. The first is the one that a message names.
fn wanted(letter: u8) -> Vec<Type> {
    use Type::{Blob, Bool, Float, Number, Text};
    let (list, dict) = (|| Type::list(Type::Any), || Type::dict(Type::Any));
    match letter {
        b'S' => vec![Text],
        b'T' => vec![Text, Number],
        b'N' => vec![Number],
        b'B' => vec![Bool],
        b'F' => vec![Number, Float],
        b'D' => vec![dict()],
        b'L' => vec![list()],
        b'i' => vec![Type::list(Number)],
        b't' => vec![Type::list(Text)],
        b'P' => vec![Text, list()],
        b'X' => vec![list(), Blob],
        b'M' => vec![Text, Number, list()],
        b'm' => vec![Number, Text, list()],
        b'A' => vec![list(), dict()],
        b'I' => vec![list(), dict(), Blob, Text],
        b'o' => vec![Text, list(), dict()],
        b'k' => vec![Type::function(), Text, Number, Bool],
        b'Z' => vec![Blob],
        b'R' => vec![list(), Blob, Text],
        b'd' => vec![Text, dict()],
        b'q' => vec![list(), dict(), Blob],
        b'b' => vec![Number, Bool],
        b'e' => vec![Text, Number, dict()],
        b'n' => vec![list(), dict(), Blob, Text, Number, Type::Object(None)],
        b'r' => vec![Text, Number, list(), Blob],
        b'O' => vec![Text, Type::function()],
        b'J' => vec![Type::Channel, Type::Job],
        b'j' => vec![Type::Job],
        b'y' => vec![Text, Blob],
        _ => Vec::new(),
    }
}
/// What is wrong with an argument when a call runs.
fn refused(name: &str, letter: u8, value: &Value) -> Option<&'static str> {
    use Value::{Blob, Dict, Float, Function, List, Number, Text};
    let of = value;
    let (fits, error) = match letter {
        b'S' => (matches!(of, Text(_)), "E1174: String"),
        b'T' => (matches!(of, Text(_) | Number(_)), "E1220: String or Number"),
        b'N' => (matches!(of, Number(_)), "E1210: Number"),
        b'B' => (
            matches!(
                of,
                Value::Special(Special::True | Special::False) | Number(0 | 1)
            ),
            "E1212: Bool",
        ),
        b'F' => (matches!(of, Number(_) | Float(_)), "E1219: Float or Number"),
        b'D' => (matches!(of, Dict(_)), "E1206: Dictionary"),
        b'L' | b'i' | b't' => (
            matches!(of, List(_)) || name == "digraph_setlist",
            "E1211: List",
        ),
        b'P' => (matches!(of, Text(_) | List(_)), "E1222: String or List"),
        b'X' => (matches!(of, List(_) | Blob(_)), "E1226: List or Blob"),
        b'M' | b'm' => (
            matches!(of, Text(_) | Number(_) | List(_)),
            "E1224: String, Number or List",
        ),
        b'A' if name.starts_with("extend") => return None,
        b'A' => (matches!(of, List(_) | Dict(_)), "E1227: List or Dictionary"),
        b'I' => (
            matches!(of, List(_) | Dict(_) | Blob(_) | Text(_)),
            "E1251: List, Dictionary, Blob or String",
        ),
        b'o' => (
            matches!(of, List(_) | Dict(_) | Text(_)),
            "E1225: String, List or Dictionary",
        ),
        b'Z' => (matches!(of, Blob(_)), "E1238: Blob"),
        b'R' => (
            matches!(of, List(_) | Blob(_) | Text(_)),
            "E1252: String, List or Blob",
        ),
        b'd' => (
            matches!(of, Text(_) | Dict(_)),
            "E1223: String or Dictionary",
        ),
        b'b' => (
            matches!(
                of,
                Number(_) | Value::Special(Special::True | Special::False)
            ),
            "E1210: Number",
        ),
        b'r' => (
            matches!(of, List(_) | Blob(_) | Text(_) | Number(_)),
            "E1301: String, Number, List or Blob",
        ),
        b'O' if matches!(name, "filter" | "foreach" | "map") => {
            return matches!(of, Number(_)).then_some("E1024: Using a Number as a String");
        }
        b'O' => (
            matches!(of, Text(_) | Function(_)),
            "E1256: String or function",
        ),
        b'J' => (
            matches!(of, Value::Channel(_) | Value::Job(_)),
            "E1217: Channel or Job",
        ),
        b'j' => (matches!(of, Value::Job(_)), "E1218: Job"),
        b'y' => (matches!(of, Text(_) | Blob(_)), "E1221: String or Blob"),
        _ => return None,
    };
    (!fits).then_some(error)
}

/// How a function that goes over the items of a value has to be: its arguments and its result.
fn over(name: &str, of: &Type) -> Option<Signature> {
    let (key, item) = match of {
        Type::List(item) => (Type::Number, (**item).clone()),
        Type::Dict(item) => (Type::Text, (**item).clone()),
        Type::Text => (Type::Number, Type::Text),
        Type::Blob => (Type::Number, Type::Number),
        _ => (Type::Any, Type::Any),
    };
    let (params, returns) = match name {
        "map" => (vec![key, item.clone()], item),
        "filter" | "indexof" => (vec![key, item], Type::Bool),
        "foreach" => (vec![key, item], Type::Unknown),
        "sort" | "uniq" => (vec![item.clone(), item], Type::Number),
        _ => return None,
    };
    Some(Signature {
        params,
        least: 0,
        rest: false,
        known: true,
        returns,
    })
}

/// Check the arguments of a call as far as their types are known.
pub(super) fn check(own: &mut Compiler, name: &'static str, given: &[Typed]) -> Result<()> {
    let Some((kinds, _)) = row(name) else {
        return Ok(());
    };
    if name == "flatten" {
        return Err("E1158: Cannot use flatten() in Vim9 script, use flattennew()");
    }
    for (at, one) in given.iter().enumerate() {
        let letter = kinds.as_bytes().get(at).copied().unwrap_or(b'*');
        if let Type::Void = one.kind {
            return own.fail("E1031: Cannot use void value");
        }
        let wanted = wanted(letter);
        if at == 0
            && matches!(
                name,
                "add"
                    | "extend"
                    | "filter"
                    | "insert"
                    | "map"
                    | "remove"
                    | "reverse"
                    | "sort"
                    | "uniq"
            )
            && own.is_constant(&one.code)
        {
            let kind = one.kind.name();
            return own.fail(format!(
                "E1307: Argument 1: Trying to modify a const {kind}"
            ));
        }
        let takes = |want: &Type| want.takes(&one.kind) != Fit::No;
        let truth = letter == b'B' && one.truth;
        // A null is not one of these, though it fits a variable for them.
        let null = matches!(one.kind, Type::Null);
        if let (Some(first), true) = (wanted.first(), null || !wanted.iter().any(takes) && !truth) {
            if letter == b'O' {
                return own.fail(format!(
                    "E1256: String or function required for argument {}",
                    at + 1
                ));
            }
            if letter == b'o' {
                return own.fail(format!(
                    "E1225: String, List or Dictionary required for argument {}",
                    at + 1
                ));
            }
            return own.fail(mismatch(first, &one.kind, at as u8 + 1));
        }
    }
    let first = given.first().map_or(&Type::Any, |one| &one.kind);
    let item = match first {
        Type::List(item) => (**item).clone(),
        Type::Blob => Type::Number,
        _ => Type::Any,
    };
    let Some(second) = given.get(1) else {
        return Ok(());
    };
    match name {
        "add" | "insert" | "index" => {
            let argument = if name == "add" { 0 } else { 2 };
            if item.takes(&second.kind) == Fit::No {
                return own.fail(mismatch(&item, &second.kind, argument));
            }
            if let (Expr::Value(value), true) = (&given[0].code, name != "index") {
                if matches!(value, Value::List(_)) {
                    return Ok(());
                }
            }
            Ok(())
        }
        "extend" => match first {
            Type::List(_) | Type::Dict(_) => {
                if first.takes(&second.kind) == Fit::No {
                    return own.fail(mismatch(first, &second.kind, 2));
                }
                let how = match first {
                    Type::List(_) => Type::Number,
                    _ => Type::Text,
                };
                match given.get(2) {
                    Some(third) if how.takes(&third.kind) == Fit::No => {
                        own.fail(mismatch(&how, &third.kind, 3))
                    }
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        },
        "remove" => match (first, &second.kind) {
            (Type::List(_) | Type::Blob, have) if Type::Number.takes(have) == Fit::No => {
                own.fail(mismatch(&Type::Number, have, 2))
            }
            _ => Ok(()),
        },
        _ => {
            let (Some(want), Type::Function(have)) = (over(name, first), &second.kind) else {
                return Ok(());
            };
            if !have.known {
                return Ok(());
            }
            let mut want = want;
            let over = matches!(name, "map" | "filter" | "foreach" | "indexof");
            if over && !own.is_declared(&given[0].code) {
                // Nobody said what the items are, so map() can make them anything.
                if name == "map" {
                    want.returns = Type::Any;
                }
                if let Some(item) = want.params.get_mut(1) {
                    *item = Type::Any;
                }
            }
            let count = have.params.len();
            if !matches!(name, "sort" | "uniq") && (have.least > 2 || count < 2 && !have.rest) {
                return Err("E176: Invalid number of arguments");
            }
            // The compiler of a lambda does not know what it gets, only what it gives.
            let two = matches!(second.code, Expr::Closure(..) | Expr::Function(_));
            let gives = want.returns.takes(&have.returns) != Fit::No;
            let pairs = want.params.iter().zip(&have.params);
            let takes = pairs.fold(true, |all, (want, have)| {
                all && (want.is_open() || have.takes(want) != Fit::No)
            });
            if gives && takes || !two && !gives && matches!(have.returns, Type::Void) {
                return Ok(());
            }
            own.fail(mismatch(&Type::Function(Rc::new(want)), &second.kind, 2))
        }
    }
}

/// What a call gives, by the types of its arguments.
pub(super) fn returns(name: &'static str, given: &[Type]) -> Type {
    let first = given.first().cloned().unwrap_or(Type::Any);
    let count = given.len();
    match name {
        "add" | "extend" | "filter" | "foreach" | "insert" | "reverse" | "slice" | "sort"
        | "uniq" => first,
        "map" => match first {
            Type::Text => Type::Any,
            first => first,
        },
        "repeat" => match first {
            Type::Number => Type::Text,
            first => first,
        },
        "copy" | "deepcopy" | "extendnew" | "mapnew" => match first {
            Type::List(_) => Type::list(Type::Any),
            Type::Dict(_) => Type::dict(Type::Any),
            Type::Text if name == "mapnew" => Type::Any,
            first => first,
        },
        "remove" => match first {
            Type::List(_) if count > 2 => first,
            Type::List(item) | Type::Dict(item) => (*item).clone(),
            Type::Blob => Type::Number,
            _ => Type::Any,
        },
        "values" => match first {
            Type::Dict(item) => Type::List(item),
            _ => Type::list(Type::Any),
        },
        "argv" if count > 0 => Type::Any,
        "getline" if count > 1 => Type::list(Type::Text),
        "getqflist" | "job_info" if count > 0 => Type::dict(Type::Any),
        "getloclist" if count > 1 => Type::dict(Type::Any),
        "getreg" if count > 2 => Type::list(Type::Text),
        "maparg" if count > 3 => Type::dict(Type::Any),
        _ => row(name).map_or(Type::Any, |(_, back)| named(back)),
    }
}
/// The same where only the name is known.
pub(super) fn returns_of(name: &[u8]) -> Type {
    let name = std::str::from_utf8(name).unwrap_or("");
    row(name).map_or(Type::Unknown, |(_, back)| named(back))
}

/// The types of the variables of the editor that are not of any type.
const VARIABLES: [(&str, &str); 7] = [
    ("bool", "false true"),
    (
        "string",
        "beval_text char charconvert_from charconvert_to cmdarg collate ctype errmsg exception \
         fcs_choice fcs_reason fname fname_diff fname_in fname_new fname_out folddashes \
         insertmode lang lc_time operator option_command option_new option_old option_oldglobal \
         option_oldlocal option_type progname progpath register scrollstart servername statusmsg \
         swapchoice swapcommand swapname termblinkresp termrbgresp termresponse termrfgresp \
         termstyleresp termu7resp this_session throwpoint warningmsg",
    ),
    (
        "number",
        "beval_bufnr beval_col beval_lnum beval_winid beval_winnr cmdbang count count1 dying \
         echospace foldend foldlevel foldstart hlsearch lnum maxcol mouse_col mouse_lnum \
         mouse_win mouse_winid numbermax numbermin numbersize prevcount profiling python3_version \
         searchforward shell_error sizeofint sizeoflong sizeofpointer t_blob t_bool t_channel \
         t_class t_dict t_enum t_enumvalue t_float t_func t_job t_list t_none t_number t_object \
         t_string t_typealias testing version versionlong vim_did_enter windowid",
    ),
    ("dict<string>", "colornames completed_item"),
    ("dict<any>", "event"),
    ("list<string>", "argv errors oldfiles"),
    ("special", "exiting none null"),
];
pub(super) fn type_of_variable(own: &[u8]) -> Type {
    let is = |name: &str| name.as_bytes() == own;
    let kind = VARIABLES.iter().find(|(_, names)| names.split(' ').any(is));
    match kind.map_or(Type::Any, |(kind, _)| named(kind)) {
        Type::Number => Type::Truth,
        kind => kind,
    }
}

/// Check the arguments of a call that runs.
pub(super) fn fits(
    editor: &mut Editor,
    name: &'static str,
    kinds: Option<&'static str>,
    given: &[Value],
) -> Result<()> {
    let Some(kinds) = kinds else {
        return Ok(());
    };
    if name == "flatten" {
        return Err("E1158: Cannot use flatten() in Vim9 script, use flattennew()");
    }
    let mut fail = |text: String| {
        editor.detail = text.into_bytes();
        Err(WHOLE)
    };
    for (at, (letter, value)) in kinds.bytes().zip(given).enumerate() {
        let error = match (name, at, value) {
            ("call" | "function" | "funcref", 0, value)
                if !matches!(value, Value::Text(_) | Value::Function(_)) =>
            {
                Some("E1256: String or function")
            }
            ("slice", 0, Value::Number(_)) => Some("E1211: List"),
            ("add" | "insert" | "index", 1, value)
                if matches!(given[0], Value::Blob(_)) && !matches!(value, Value::Number(_)) =>
            {
                Some("E1210: Number")
            }
            ("remove", 1, value)
                if matches!(given[0], Value::Blob(_) | Value::List(_))
                    && !matches!(value, Value::Number(_)) =>
            {
                Some("E1210: Number")
            }
            _ => refused(name, letter, value),
        };
        if let Some(error) = error {
            if error.starts_with("E1024") {
                return Err(error);
            }
            return fail(format!("{error} required for argument {}", at + 1));
        }
    }
    if let ("insert" | "extend", [first, second, ..]) = (name, given) {
        let item = match first {
            Value::List(list) => list.item(),
            Value::Dict(dict) => dict.item(),
            _ => None,
        };
        let Some(item) = item else {
            return Ok(());
        };
        match (name, first, second) {
            ("insert", _, value) if !item.admits(value) => {
                return fail(mismatch(&item, &Type::of(value), 0));
            }
            ("extend", Value::List(_), Value::List(_)) => {
                let want = Type::List(item);
                if !want.admits(second) {
                    return fail(mismatch(&want, &Type::of(second), 2) + " in extend()");
                }
            }
            ("extend", Value::Dict(_), Value::Dict(_)) => {
                let want = Type::Dict(item);
                if !want.admits(second) {
                    return fail(mismatch(&want, &Type::of(second), 2) + " in extend()");
                }
            }
            _ => {}
        }
    }
    Ok(())
}
/// The type that map() has to keep to for the items of a list or a dictionary that was
/// declared. One that nothing else holds, and that has no variable, can have other items from now
/// on.
pub(super) fn item_of_map(given: &[Value], free: Free) -> Option<Rc<Type>> {
    let can = |holders| free == Free::Alone && holders == 1;
    match given.first()? {
        Value::List(list) if can(Rc::strong_count(list)) => list.free(),
        Value::Dict(dict) if can(Rc::strong_count(dict)) => dict.free(),
        _ => {}
    }
    match given.first()? {
        Value::List(list) => list.item(),
        Value::Dict(dict) => dict.item(),
        _ => None,
    }
}
/// The same where map() is called by its name or by a value that has it.
pub(super) fn item_of_called(callee: &Value, given: &[Value]) -> Option<Rc<Type>> {
    let (name, first) = match callee {
        Value::Function(callee) if callee.function.is_none() => {
            (&callee.name, callee.given.first())
        }
        Value::Text(name) => (name, None),
        _ => return None,
    };
    let first = first.or_else(|| given.first()).filter(|_| name == b"map")?;
    item_of_map(std::slice::from_ref(first), Free::Never)
}
impl Editor {
    /// Fail if what a function made for map() can't be an item. This comes before it is one.
    pub(crate) fn may_map(&mut self, item: Option<&Rc<Type>>, made: &Value) -> Result<()> {
        let Some(item) = item.filter(|item| !item.admits(made)) else {
            return Ok(());
        };
        self.detail = (mismatch(item, &Type::of(made), 0) + " in map()").into_bytes();
        Err(WHOLE)
    }
}
