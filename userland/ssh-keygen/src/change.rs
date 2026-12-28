//! Another passphrase, or another comment, for a key that is there.
use crate::{
    beside, load,
    make::{save, write_public},
    new_passphrase,
    options::{Form, Options},
    print, shown, there, Exit, Result, Secret,
};
use bu_ssh::ask;

pub fn password(options: &Options) -> Result<()> {
    let file = there(options)?;
    let failed = format!("Failed to load key {}", file.display());
    let old = options.old.as_deref();
    let (key, _) = load(&file, old, "Enter old passphrase: ", &failed)?;
    if let Some(comment) = key.comment() {
        print(&format!("Key has comment '{}'\n", shown(comment)))?;
    }
    let asked;
    let secret: &[u8] = match &options.new {
        Some(given) => given,
        None => {
            let prompt = "Enter new passphrase (empty for no passphrase): ";
            let Some(new) = new_passphrase(prompt, false)? else {
                print("Pass phrases do not match.  Try again.\n")?;
                return Err(Exit(1));
            };
            asked = new;
            &asked
        }
    };
    let comment = key.comment().unwrap_or_default();
    save(options, options.form, &key, comment, secret, &file, false)?;
    print("Your identification has been saved with the new passphrase.\n")
}

pub fn comment(options: &Options) -> Result<()> {
    let file = there(options)?;
    let failed = format!("Cannot load private key \"{}\"", file.display());
    let old = options.old.as_deref();
    let (key, secret) = load(&file, old, "Enter passphrase: ", &failed)?;
    let before = key.comment().unwrap_or_default();
    print(&match before.is_empty() && key.comment().is_none() {
        true => "No existing comment\n".to_owned(),
        false => format!("Old comment: {}\n", shown(before)),
    })?;
    let new = match &options.comment {
        Some(new) => new.clone(),
        None => {
            print("New comment: ")?;
            ask::read_line().map_err(|_| Exit(1))?
        }
    };
    if Some(&new[..]) == key.comment() {
        return print("No change to comment\n");
    }
    let secret = secret.unwrap_or(Secret(Vec::new()));
    // Only this form has a place for it.
    save(options, Form::Usual, &key, &new, &secret, &file, false)?;
    write_public(key.public(), &new, &beside(&file, ".pub"), false)?;
    print(&match new.is_empty() {
        true => "Comment removed\n".to_owned(),
        false => format!("Comment '{}' applied\n", shown(&new)),
    })
}
