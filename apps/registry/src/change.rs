//! Everything that changes the registry goes through here, and can be turned round: undoing is the opposite change.
//! Each looks first if things are still as they were. If something else changed them meanwhile, it does nothing.

use std::path::PathBuf;

use fast_common::hive::{self, Error, Place, Result, Tree, Value};
use fast_common::text;

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A value is made (nothing before), changed or deleted (nothing after).
    Value {
        place: Place,
        name: String,
        before: Option<Value>,
        after: Option<Value>,
    },
    ValueName {
        place: Place,
        from: String,
        to: String,
    },
    /// A key is made or deleted, with everything in it.
    Key {
        place: Place,
        before: Option<Tree>,
        after: Option<Tree>,
    },
    /// `place` has the old name.
    KeyName {
        place: Place,
        to: String,
    },
}

fn different<T>() -> Result<T> {
    Err(Error::Other("Something else has changed it meanwhile. Nothing was done.".into()))
}

/// The key a renamed one is afterwards.
fn renamed(place: &Place, to: &str) -> Place {
    place.parent().unwrap_or_default().join(to)
}

/// The order in which Windows lists things doesn't matter.
fn same(a: &Tree, b: &Tree) -> bool {
    let of = |name: &str, tree: &Tree| tree.keys.iter().find(|k| k.0 == name).map(|k| k.1.clone());
    a.values.len() == b.values.len()
        && a.keys.len() == b.keys.len()
        && a.values.iter().all(|v| b.values.contains(v))
        && a.keys.iter().all(|(name, tree)| of(name, b).is_some_and(|other| same(tree, &other)))
}

impl Change {
    pub fn opposite(&self) -> Change {
        match self.clone() {
            Change::Value { place, name, before, after } => Change::Value { place, name, before: after, after: before },
            Change::ValueName { place, from, to } => Change::ValueName { place, from: to, to: from },
            Change::Key { place, before, after } => Change::Key { place, before: after, after: before },
            Change::KeyName { place, to } => {
                Change::KeyName { place: renamed(&place, &to), to: place.name().to_string() }
            }
        }
    }

    pub fn carry_out(&self) -> Result<()> {
        match self {
            Change::Value { place, name, before, after } => {
                if hive::value(place, name) != *before {
                    return different();
                }
                match after {
                    Some(value) => hive::set(place, value),
                    None => hive::delete_value(place, name),
                }
            }
            Change::ValueName { place, from, to } => {
                let Some(value) = hive::value(place, from) else { return different() };
                // another way of writing the same name is no other value
                if !from.eq_ignore_ascii_case(to) && hive::value(place, to).is_some() {
                    return Err(Error::Other(format!("There is a value called {to} already.")));
                }
                if from.eq_ignore_ascii_case(to) {
                    hive::delete_value(place, from)?;
                    return hive::set(place, &Value { name: to.clone(), ..value });
                }
                hive::set(place, &Value { name: to.clone(), ..value })?;
                hive::delete_value(place, from)
            }
            Change::Key { place, before: None, after: Some(tree) } => hive::write_tree(place, tree),
            Change::Key { place, before: Some(tree), after: None } => {
                if !same(&hive::read_tree(place)?, tree) {
                    return different();
                }
                hive::delete_key(place).map(drop)
            }
            Change::Key { .. } => Ok(()),
            Change::KeyName { place, to } => hive::rename_key(place, to),
        }
    }

    /// The key to show after it.
    pub fn place(&self) -> Place {
        match self {
            Change::Value { place, .. } | Change::ValueName { place, .. } => place.clone(),
            Change::Key { place, after: None, .. } => place.parent().unwrap_or_default(),
            Change::Key { place, .. } => place.clone(),
            Change::KeyName { place, to } => renamed(place, to),
        }
    }

    /// The value it is about.
    pub fn value(&self) -> Option<&str> {
        match self {
            Change::Value { name, after: Some(_), .. } => Some(name),
            Change::ValueName { to, .. } => Some(to),
            _ => None,
        }
    }
}

/// How many of a deleted key's copies are kept.
const KEPT: usize = 40;

pub fn copies() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Akulav").join("Fast Registry"))
}

/// Saves a key as a file before it is deleted, for when this window is long closed.
pub fn keep_copy(place: &Place, tree: &Tree) -> std::result::Result<(), String> {
    let folder = copies().ok_or("There is no place for a copy.")?;
    let [y, m, d, h, min, s] = text::to_local(std::time::SystemTime::now()).unwrap_or_default();
    let name: String = place.name().chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(60).collect();
    let mut words = hive::HEAD.to_string();
    hive::write_out(place, tree, &mut words);
    // two in the same second
    let file = |n: u32| {
        let more = if n == 0 { String::new() } else { format!(" ({n})") };
        folder.join(format!("{y:04}-{m:02}-{d:02} {h:02}.{min:02}.{s:02} {name}{more}.reg"))
    };
    let free = (0..100).map(file).find(|f| !f.exists()).ok_or("There is no name left for a copy.")?;
    hive::save(&free, &words).map_err(|e| format!("The copy could not be saved, so nothing was deleted: {e}"))?;
    let files = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|f| f.path());
    let mut files: Vec<PathBuf> = files.filter(|f| f.extension().is_some_and(|e| e == "reg")).collect();
    files.sort();
    for old in &files[..files.len().saturating_sub(KEPT)] {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_common::hive::{USER, text_data};

    #[test]
    fn everything_can_be_turned_round() {
        let place = Place::new(USER, &format!("Software\\Akulav\\Test registry {}", std::process::id()));
        let _ = hive::delete_key(&place);
        let value = |name: &str, text: &str| Value { name: name.into(), kind: 1, data: text_data(text) };
        let made = Change::Key { place: place.clone(), before: None, after: Some(Tree::default()) };
        made.carry_out().unwrap();
        assert!(made.carry_out().is_err(), "it is there already");
        let set = |before, after| Change::Value { place: place.clone(), name: "a".into(), before, after };
        let changes = [
            set(None, Some(value("a", "1"))),
            set(Some(value("a", "1")), Some(value("a", "2"))),
            Change::ValueName { place: place.clone(), from: "a".into(), to: "A".into() },
            Change::ValueName { place: place.clone(), from: "A".into(), to: "b".into() },
            Change::Key { place: place.join("k"), before: None, after: Some(Tree::default()) },
            Change::KeyName { place: place.join("k"), to: "l".into() },
        ];
        let mut before = Vec::new();
        for change in &changes {
            before.push(hive::read_tree(&place).unwrap());
            change.carry_out().unwrap_or_else(|e| panic!("{change:?}: {e}"));
        }
        assert_eq!((changes[3].value(), changes[5].place()), (Some("b"), place.join("l")));
        for (change, was) in changes.iter().zip(before).rev() {
            assert_eq!(change.opposite().opposite(), *change);
            change.opposite().carry_out().unwrap_or_else(|e| panic!("back {change:?}: {e}"));
            assert!(same(&hive::read_tree(&place).unwrap(), &was), "{change:?}");
        }
        // someone else was here: nothing is written over, nothing is deleted
        hive::set(&place, &value("a", "theirs")).unwrap();
        assert!(set(None, Some(value("a", "ours"))).carry_out().is_err());
        assert!(made.opposite().carry_out().is_err());
        hive::set(&place, &value("b", "")).unwrap();
        assert!(Change::ValueName { place: place.clone(), from: "a".into(), to: "b".into() }.carry_out().is_err());
        let tree = hive::read_tree(&place).unwrap();
        let gone = Change::Key { place: place.clone(), before: Some(tree.clone()), after: None };
        gone.carry_out().unwrap();
        gone.opposite().carry_out().unwrap();
        assert!(same(&hive::read_tree(&place).unwrap(), &tree));
        hive::delete_key(&place).unwrap();
    }
}
