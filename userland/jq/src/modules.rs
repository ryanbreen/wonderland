//! Files with functions or data for `import` and `include`, and how a program is put together.
use crate::compile::{Compiler, Exports, Shared};
use crate::machine::Machine;
use crate::object::Object;
use crate::operate::{fail, Result as Outcome};
use crate::read::Reader;
use crate::syntax::{Import, Mistake, Parser, Program};
use crate::tree::Tree;
use crate::value::Value;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

type Result<T> = std::result::Result<T, Vec<String>>;

/// Where modules are, and those that were read.
#[derive(Default)]
pub struct Modules {
    /// The directories to look in, as they were given.
    pub search: Vec<String>,
    /// What every program and module knows.
    pub constants: Vec<(String, Value)>,
    done: HashMap<PathBuf, Exports>,
    open: Vec<PathBuf>,
}

impl Modules {
    pub fn new(search: Vec<String>, constants: Vec<(String, Value)>) -> Self {
        Self { search, constants, ..Default::default() }
    }
}

/// The text of a mistake.
pub fn told(text: &str, file: &str, mistake: &Mistake) -> String {
    let Some((line, spaces)) = mistake.at else {
        return format!("jq: error: {}", mistake.message);
    };
    let source = text.lines().nth(line - 1).unwrap_or_default();
    format!(
        "jq: error: {} at {file}, line {line}:\n{source}{}",
        mistake.message,
        " ".repeat(spaces)
    )
}

/// The directory of this program.
pub fn own_directory() -> Value {
    match std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        Some(directory) => directory.as_os_str().as_encoded_bytes().into(),
        None => Value::Null,
    }
}

/// A path from the root on, without `.` and `..`.
pub fn whole(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let mut all = std::env::current_dir().unwrap_or_default();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(all.pop()),
            part => all.push(part),
        }
    }
    all
}

/// A directory to look in, with what a tilde and `$ORIGIN` stand for.
fn directory(path: &str, from: &Path) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os("HOME").unwrap_or_default();
        return Path::new(&home).join(rest);
    }
    if let Some(rest) = path.strip_prefix("$ORIGIN/") {
        let own = own_directory();
        return Path::new(own.text().unwrap_or_default()).join(rest);
    }
    match path {
        // The original takes this one for the directory that it was started in.
        "." => PathBuf::from("."),
        path => from.join(path),
    }
}

/// The file of a module, or a message.
fn find(search: &[String], import: &Import, from: &Path) -> std::result::Result<PathBuf, String> {
    let name = import.path.as_str();
    let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty()).collect();
    if parts.contains(&"..") {
        return Err(format!(
            "Relative paths to modules may not traverse to parent directories ({name})"
        ));
    }
    if parts.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(format!("module names must not have equal consecutive components: {name}"));
    }
    let given = match &import.about {
        Some(Value::Object(about)) => about.get(b"search").cloned(),
        _ => None,
    };
    let places: Vec<PathBuf> = match &given {
        Some(Value::Array(paths)) => {
            let paths = paths.as_slice().iter().map(|path| path.text().unwrap_or_default());
            paths.take_while(|path| !path.is_empty()).map(|path| directory(path, from)).collect()
        }
        Some(path) if path.text().is_some() => {
            vec![directory(path.text().unwrap_or_default(), from)]
        }
        _ => {
            let paths = search.iter().take_while(|path| !path.is_empty());
            let paths = paths.map(|path| directory(path, Path::new("")));
            std::iter::once(PathBuf::from(".")).chain(paths).collect()
        }
    };
    let ending = if import.data { "json" } else { "jq" };
    let last = parts.last().copied().unwrap_or_default();
    for place in places {
        for file in [
            format!("{name}.{ending}"),
            format!("{name}/{last}.{ending}"),
            format!("{name}/jq/main.{ending}"),
        ] {
            let path = PathBuf::from(format!("{}/{file}", place.display()));
            if path.is_file() {
                return Ok(whole(&path));
            }
        }
    }
    Err(format!("module not found: {name}"))
}

fn plain(message: String) -> Vec<String> {
    vec![format!("jq: error: {message}\n")]
}

fn text_of(path: &Path) -> Result<String> {
    match std::fs::read(path) {
        Ok(text) => Ok(crate::utf8::lossy(&text)),
        Err(error) => Err(plain(format!(
            "Could not open {}: {}",
            path.display(),
            bu_sys::errno::reason(&error)
        ))),
    }
}

/// All values in a file.
pub fn values(text: &[u8]) -> std::result::Result<Value, String> {
    let mut reader = Reader::of(text);
    let mut all = Vec::new();
    while let Some(value) = reader.value()? {
        all.push(value);
    }
    Ok(all.into())
}

fn parsed(text: &str, file: &str) -> Result<Program> {
    Parser::new(text, file).program().map_err(|mistakes| {
        mistakes.iter().map(|mistake| told(text, file, mistake)).collect()
    })
}

/// A module's text and what is in it.
fn module(path: &Path) -> Result<(String, Program)> {
    let text = text_of(path)?;
    let program = parsed(&text, &path.to_string_lossy())?;
    if program.body.is_some() {
        let message = "library should only have function definitions, not a main expression";
        return Err(vec![format!("jq: error: jq: error: {message}\n<unknown location>")]);
    }
    Ok((text, program))
}

/// What the imports of a program or a module bring.
struct Imported {
    values: Vec<(String, Value)>,
    functions: Vec<(Option<String>, Exports)>,
}

fn imported(imports: &[Import], from: &Path, shared: &mut Shared) -> Result<Imported> {
    let mut all = Imported { values: Vec::new(), functions: Vec::new() };
    for import in imports {
        let path = find(&shared.modules.search, import, from).map_err(plain)?;
        let name = import.name.clone();
        if !import.data {
            all.functions.push((name, load(&path, shared)?));
            continue;
        }
        let text = std::fs::read(&path).map_err(|error| error.to_string());
        let value = text.and_then(|text| values(&text)).map_err(|message| {
            vec![format!("jq: error loading data file {}: {message}\n", path.display())]
        })?;
        let name = name.unwrap_or_default();
        all.values.push((format!("{name}::{name}"), value.clone()));
        all.values.push((name, value));
    }
    Ok(all)
}

/// A compiler that knows what a program or a module can use, and how many names that are.
fn prepared<'a>(
    text: &'a str,
    file: &'a str,
    imported: Imported,
    shared: &'a mut Shared,
) -> Compiler<'a> {
    let constants = shared.modules.constants.clone();
    let mut compiler = Compiler::new(text, file, shared);
    for (name, value) in constants.into_iter().chain(imported.values) {
        compiler.constant(&name, value);
    }
    for (name, functions) in imported.functions {
        compiler.import(name.as_deref(), &functions);
    }
    compiler
}

/// The functions of a module.
fn load(path: &Path, shared: &mut Shared) -> Result<Exports> {
    if let Some(done) = shared.modules.done.get(path) {
        return Ok(done.clone());
    }
    if shared.modules.open.iter().any(|open| open == path) {
        return Err(plain(format!("circular import of {}", path.display())));
    }
    let (text, program) = module(path)?;
    shared.modules.open.push(path.into());
    let from = path.parent().unwrap_or(Path::new("/"));
    let imported = imported(&program.imports, from, shared)?;
    shared.modules.open.pop();
    let file = path.to_string_lossy();
    let mut compiler = prepared(&text, &file, imported, shared);
    let first = compiler.names();
    for definition in &program.definitions {
        compiler.define(definition);
    }
    let exports = compiler.exports(first);
    shared.modules.done.insert(path.into(), exports.clone());
    Ok(exports)
}

/// The program itself. FROM is the directory that its modules are looked for in.
pub fn program(text: &str, from: &Path, shared: &mut Shared) -> Result<Tree> {
    const FILE: &str = "<top-level>";
    let program = parsed(text, FILE)?;
    let home = std::env::var_os("HOME").map(|home| Path::new(&home).join(".jq"));
    let own = match home.filter(|path| path.is_file()) {
        Some(path) => load(&whole(&path), shared)?,
        None => Vec::new(),
    };
    let mut imported = imported(&program.imports, from, shared)?;
    imported.functions.insert(0, (None, own));
    let mut compiler = prepared(text, FILE, imported, shared);
    for definition in &program.definitions {
        compiler.define(definition);
    }
    let tree = match &program.body {
        Some(body) => compiler.tree(body),

        None => return Err(vec!["jq: error: Top-level program not given (try \".\")".into()]),
    };
    let mistakes = compiler.mistakes();
    if mistakes.is_empty() {
        Ok(tree)
    } else {
        Err(mistakes)
    }
}

/// What `modulemeta` tells about a module.
pub fn about(machine: &Machine, name: &str) -> Outcome<Value> {
    let mut about = Object::default();
    about.insert("search".into(), machine.search.clone());
    let about = Some(about.into());
    let import = Import { path: name.into(), name: None, data: false, about };
    let path = match find(&[], &import, Path::new("")) {
        Ok(path) => path,
        Err(message) => return fail(message),
    };
    let (_, program) = match module(&path) {
        Ok(module) => module,
        Err(messages) => {
            for message in messages {
                bu_sys::eprintln!("{message}");
            }
            return Ok(Value::Null);
        }
    };
    let mut all = match program.about {
        Some(Value::Object(about)) => (*about).clone(),
        _ => Object::default(),
    };
    let depends = program.imports.into_iter().map(|import| {
        let mut depends = match import.about {
            Some(Value::Object(about)) => (*about).clone(),
            _ => Object::default(),
        };
        if let Some(name) = import.name {
            depends.insert("as".into(), name.into());
        }
        depends.insert("is_data".into(), import.data.into());
        depends.insert("relpath".into(), import.path.into());
        depends.into()
    });
    all.insert("deps".into(), depends.collect::<Vec<_>>().into());
    let functions = program.definitions.iter();
    let functions = functions.map(|it| format!("{}/{}", it.name, it.parameters.len()).into());
    all.insert("defs".into(), functions.collect::<Vec<_>>().into());
    Ok(all.into())
}
