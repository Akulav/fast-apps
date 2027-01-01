//! Takes away what the user has ticked. Files go to the recycle bin; what is in the registry is written into a file first,
//! which "Put back" reads again. If that file can't be written, nothing is taken from the registry.

use std::path::{Path, PathBuf};

use fast_common::{hive, shell};
use windows::Win32::Foundation::HWND;

use crate::scan::{Item, What};

/// What became of it all.
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub gone: Vec<What>,
    pub failed: Vec<(String, String)>,
}

pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Akulav").join("Fast Debloat"))
}

/// What was taken from the registry before: the files, the newest first.
pub fn kept() -> Vec<PathBuf> {
    let Some(folder) = folder() else { return Vec::new() };
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    let mut files: Vec<PathBuf> = files.filter(|f| f.extension().is_some_and(|e| e == "reg")).collect();
    files.sort_by(|a, b| b.cmp(a));
    files
}

/// Only what lies directly in one of the places that were searched, or a shortcut: whatever goes wrong elsewhere,
/// nothing larger is ever deleted.
fn allowed(path: &Path, roots: &[PathBuf]) -> bool {
    let shortcut = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) && path.is_file();
    shortcut
        || path.parent().is_some_and(|p| roots.iter().any(|r| r == p)) && !roots.iter().any(|r| r.starts_with(path))
}

/// Writes down what is in the registry, then deletes it there.
fn registry(items: &[&Item], file: &Path, done: &mut Done) {
    let ready = save(items, file, done);
    take(&ready, done);
}

/// Writes down what is in the registry, for something that is removed completely. What is gone already needs no copy.
pub fn keep(items: &[Item]) -> Result<(), String> {
    let items: Vec<&Item> = items.iter().filter(|i| !matches!(i.what, What::Path(_))).collect();
    let (Some(folder), mut done) = (folder(), Done::default()) else {
        return Err("There is no place for a copy.".into());
    };
    save(&items, &folder.join(format!("{}.reg", stamp())), &mut done);
    done.failed.into_iter().next().map_or(Ok(()), |(name, why)| Err(format!("Nothing was removed. {name}: {why}")))
}

/// Returns what stands in the file now and may go.
fn save<'a>(items: &[&'a Item], file: &Path, done: &mut Done) -> Vec<&'a Item> {
    let mut text = hive::HEAD.to_string();
    let mut ready = Vec::new();
    for item in items {
        let kept = match &item.what {
            What::Key(place) => hive::read_tree(place).map(|tree| hive::write_out(place, &tree, &mut text)),
            What::Value(place, name) => match hive::value(place, name) {
                Some(value) => {
                    let tree = hive::Tree { values: vec![value], keys: Vec::new() };
                    hive::write_out(place, &tree, &mut text);
                    Ok(())
                }
                None => Err(hive::Error::Other("It is gone already.".into())),
            },
            What::Path(_) => continue,
        };
        match kept {
            Ok(()) => ready.push(*item),
            Err(e) => done.failed.push((item.name.clone(), e.to_string())),
        }
    }
    if ready.is_empty() {
        return ready;
    }
    if let Err(e) = hive::save(file, &text) {
        let why = format!("Nothing was taken from the registry, because the copy could not be saved: {e}");
        done.failed.push(("Registry".into(), why));
        return Vec::new();
    }
    ready
}

/// Deletes in the registry what was written down before.
pub fn take(items: &[&Item], done: &mut Done) {
    for item in items {
        let result = match &item.what {
            What::Key(place) => hive::delete_key(place).map(drop),
            What::Value(place, name) => hive::delete_value(place, name),
            What::Path(_) => continue,
        };
        match result {
            Ok(()) => done.gone.push(item.what.clone()),
            Err(e) => done.failed.push((item.name.clone(), e.to_string())),
        }
    }
}

/// "2026-12-30 14.05.07", for the name of a file.
fn stamp() -> String {
    let [y, m, d, h, min, s] = fast_common::text::to_local(std::time::SystemTime::now()).unwrap_or_default();
    format!("{y:04}-{m:02}-{d:02} {h:02}.{min:02}.{s:02}")
}

pub fn clean(window: isize, items: &[Item], roots: &[PathBuf]) -> Done {
    let mut done = Done::default();
    let in_registry: Vec<&Item> = items.iter().filter(|i| !matches!(i.what, What::Path(_))).collect();
    if let (false, Some(folder)) = (in_registry.is_empty(), folder()) {
        registry(&in_registry, &folder.join(format!("{}.reg", stamp())), &mut done);
    }
    let mut paths = Vec::new();
    for item in items {
        if let What::Path(path) = &item.what {
            if allowed(path, roots) {
                paths.push((item, path.clone()));
            } else {
                done.failed.push((item.name.clone(), "It is not where such things are.".into()));
            }
        }
    }
    if !paths.is_empty() {
        let list: Vec<PathBuf> = paths.iter().map(|p| p.1.clone()).collect();
        shell::recycle(HWND(window as _), &list);
        for (item, path) in paths {
            if std::fs::symlink_metadata(&path).is_err() {
                done.gone.push(item.what.clone());
            } else {
                done.failed.push((item.name.clone(), "It is still there: a program may be using it.".into()));
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Kind;
    use fast_common::hive::{Place, Tree, USER, Value, text_data};

    #[test]
    fn only_where_it_belongs() {
        let roots = [PathBuf::from("C:\\Program Files"), PathBuf::from("C:\\Users\\a\\AppData\\Local")];
        for (path, wanted) in [
            ("C:\\Program Files\\Old", true),
            ("C:\\Users\\a\\AppData\\Local\\Old", true),
            ("C:\\Program Files", false),
            ("C:\\Program Files\\Old\\deeper", false),
            ("C:\\Users\\a", false),
            ("C:\\", false),
            ("C:\\nothing.lnk", false),
        ] {
            assert_eq!(allowed(Path::new(path), &roots), wanted, "{path}");
        }
        assert!(!allowed(Path::new("C:\\Users"), &[PathBuf::from("C:\\"), PathBuf::from("C:\\Users\\a")]));
    }

    #[test]
    fn it_can_be_put_back() {
        let place = Place::new(USER, &format!("Software\\Akulav\\Test leftovers {}", std::process::id()));
        let value = |name: &str| Value { name: name.into(), kind: 1, data: text_data("words") };
        let tree = Tree { values: vec![value("a"), value("b")], keys: vec![("in it".into(), Tree::default())] };
        let _ = hive::delete_key(&place);
        hive::write_tree(&place, &tree).unwrap();
        let item =
            |what| Item { kind: Kind::Settings, what, name: "x".into(), why: String::new(), sure: true, size: None };
        let file = std::env::temp_dir().join(format!("fast-leftovers-{}", std::process::id())).join("kept.reg");
        // one value
        let mut done = Done::default();
        registry(&[&item(What::Value(place.clone(), "a".into()))], &file, &mut done);
        assert_eq!((done.gone.len(), done.failed.len()), (1, 0));
        assert_eq!(hive::values(&place).unwrap(), [value("b")]);
        // the file is there already: nothing may be deleted without a copy
        let mut done = Done::default();
        registry(&[&item(What::Key(place.clone()))], &file, &mut done);
        assert!(done.gone.is_empty() && done.failed.len() == 1 && hive::exists(&place));
        hive::load(&file).unwrap();
        assert_eq!(hive::values(&place).unwrap().len(), 2);
        std::fs::remove_file(&file).unwrap();
        // all of it, and back
        let mut done = Done::default();
        registry(&[&item(What::Key(place.clone()))], &file, &mut done);
        assert!(done.failed.is_empty() && !hive::exists(&place));
        hive::load(&file).unwrap();
        assert_eq!(hive::keys(&place).unwrap(), ["in it"]);
        hive::delete_key(&place).unwrap();
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
