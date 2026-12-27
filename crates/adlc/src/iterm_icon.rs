//! The Mentimeter tab icon that iTerm2 reads from its settings folder.
//!
//! iTerm2 merges `graphic_icons.json` and `graphic_colors.json` over its own icon tables and
//! keeps the alpha of `graphic_<name>.png`. Setup adds the entries and image only when a file
//! lacks the `mentimeter` entry and leaves a file alone when it is not a JSON object or is a
//! symbolic link. Uninstall removes only what setup writes.

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const ICONS_FILE: &str = "graphic_icons.json";
const COLORS_FILE: &str = "graphic_colors.json";
const IMAGE_FILE: &str = "graphic_mentimeter.png";
const ICON_PNG: &[u8] = include_bytes!("../assets/graphic_mentimeter.png");

fn icons_value() -> Value {
    serde_json::json!(["adlc-next", "adlc"])
}

fn colors_value() -> Value {
    serde_json::json!("#5769E7")
}

/// The iTerm2 settings folder in the home folder, when a home folder is known.
pub(crate) fn folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("iTerm2"),
    )
}

// Keep the key order of the user's JSON files. `preserve_order` would change JSON bytes across
// the workspace, so parse only the top-level object into a vector of raw values.
#[derive(Default)]
struct Ordered(Vec<(String, Box<RawValue>)>);

impl Ordered {
    fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|(name, _)| name == key)
    }

    fn put(&mut self, key: &str, value: &Value) {
        let raw =
            RawValue::from_string(serde_json::to_string(value).expect("JSON value")).expect("JSON");
        if let Some((_, old)) = self.0.iter_mut().find(|(name, _)| name == key) {
            *old = raw;
        } else {
            self.0.push((key.into(), raw));
        }
    }

    fn entry_equals(&self, key: &str, value: &Value) -> bool {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .is_some_and(|(_, raw)| {
                serde_json::from_str::<Value>(raw.get()).is_ok_and(|found| found == *value)
            })
    }

    fn remove_if_equals(&mut self, key: &str, value: &Value) -> bool {
        let Some(index) = self.0.iter().position(|(name, _)| name == key) else {
            return false;
        };
        let same =
            serde_json::from_str::<Value>(self.0[index].1.get()).is_ok_and(|found| found == *value);
        if same {
            self.0.remove(index);
        }
        same
    }
}

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderedVisitor;
        impl<'de> Visitor<'de> for OrderedVisitor {
            type Value = Ordered;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Ordered, M::Error> {
                let mut fields: Vec<(String, Box<RawValue>)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if fields.iter().any(|(name, _)| name == &key) {
                        return Err(serde::de::Error::custom(format!("duplicate key {key}")));
                    }
                    fields.push((key, value));
                }
                Ok(Ordered(fields))
            }
        }
        deserializer.deserialize_map(OrderedVisitor)
    }
}

impl Serialize for Ordered {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

enum JsonFile {
    Absent,
    Obj(Ordered),
    Skipped(String),
}

fn read_object(path: &Path) -> io::Result<JsonFile> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(JsonFile::Absent),
        Err(error) => {
            return Err(io::Error::other(format!(
                "Cannot read {}: {error}. Check its permissions, then retry",
                path.display()
            )));
        }
        Ok(meta) if meta.file_type().is_symlink() => {
            return Ok(JsonFile::Skipped(format!(
                "Left {} alone: it is a symbolic link.",
                path.display()
            )));
        }
        Ok(meta) if !meta.is_file() => {
            return Ok(JsonFile::Skipped(format!(
                "Left {} alone: it is not a JSON object.",
                path.display()
            )));
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|error| {
        io::Error::other(format!(
            "Cannot read {}: {error}. Check its permissions, then retry",
            path.display()
        ))
    })?;
    match serde_json::from_slice::<Ordered>(&bytes) {
        Ok(object) => Ok(JsonFile::Obj(object)),
        Err(_) => Ok(JsonFile::Skipped(format!(
            "Left {} alone: it is not a JSON object.",
            path.display()
        ))),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a unique temporary file name reads the system clock"
)]
fn temp_name(target: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let nonce = COUNTER.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(
        ".{}.{}.{nanos:x}.{nonce:x}.tmp",
        target.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ))
}

fn write_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = temp_name(target);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|error| {
            io::Error::other(format!(
                "Cannot write {}: {error}. Check that its folder is writable, then retry",
                target.display()
            ))
        })?;
    use std::io::Write;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&tmp, target));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|error| {
        io::Error::other(format!(
            "Cannot write {}: {error}. Check that its folder is writable, then retry",
            target.display()
        ))
    })
}

fn write_object(path: &Path, object: &Ordered) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(object)
        .map_err(|error| io::Error::other(format!("Cannot format {}: {error}", path.display())))?;
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

fn add_entry(file: JsonFile, path: &Path, value: &Value) -> io::Result<()> {
    match file {
        JsonFile::Absent => {
            let mut object = Ordered::default();
            object.put("mentimeter", value);
            write_object(path, &object)
        }
        JsonFile::Obj(mut object) => {
            object.put("mentimeter", value);
            write_object(path, &object)
        }
        JsonFile::Skipped(_) => Ok(()),
    }
}

fn read_regular(path: &Path, notes: &mut Vec<String>) -> io::Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io::Error::other(format!(
            "Cannot read {}: {error}. Check its permissions, then retry",
            path.display()
        ))),
        Ok(meta) if meta.file_type().is_symlink() => {
            notes.push(format!(
                "Left {} alone: it is a symbolic link.",
                path.display()
            ));
            Ok(None)
        }
        Ok(meta) if !meta.is_file() => {
            notes.push(format!(
                "Left {} alone: it is not a regular file.",
                path.display()
            ));
            Ok(None)
        }
        Ok(_) => std::fs::read(path).map(Some).map_err(|error| {
            io::Error::other(format!(
                "Cannot read {}: {error}. Check its permissions, then retry",
                path.display()
            ))
        }),
    }
}

/// Adds the Mentimeter entries and image to `folder`. Returns the lines that name a file that
/// was left alone.
pub fn install(folder: &Path) -> io::Result<Vec<String>> {
    let icons_path = folder.join(ICONS_FILE);
    let colors_path = folder.join(COLORS_FILE);
    let icons = read_object(&icons_path)?;
    let colors = read_object(&colors_path)?;
    let mut notes = Vec::new();
    if let JsonFile::Skipped(note) = &icons {
        notes.push(note.clone());
    }
    if let JsonFile::Skipped(note) = &colors {
        notes.push(note.clone());
    }
    let names_mentimeter =
        |file: &JsonFile| matches!(file, JsonFile::Obj(object) if object.contains("mentimeter"));
    let icons_entry = icons_value();
    let colors_entry = colors_value();
    let own_entry = |file: &JsonFile, value: &Value| matches!(file, JsonFile::Obj(object) if object.entry_equals("mentimeter", value));
    let icons_named = names_mentimeter(&icons);
    let colors_named = names_mentimeter(&colors);
    let icons_own = own_entry(&icons, &icons_entry);
    let colors_own = own_entry(&colors, &colors_entry);
    // A file that skipped a past install, or lost the write after the other file succeeded,
    // leaves an entry that setup wrote. Setup adds the missing entry on a later run.
    if !icons_named && (!colors_named || colors_own) {
        add_entry(icons, &icons_path, &icons_entry)?;
    }
    if !colors_named && (!icons_named || icons_own) {
        add_entry(colors, &colors_path, &colors_entry)?;
    }
    let image_path = folder.join(IMAGE_FILE);
    match std::fs::symlink_metadata(&image_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_atomic(&image_path, ICON_PNG)?;
        }
        Err(error) => {
            return Err(io::Error::other(format!(
                "Cannot read {}: {error}. Check its permissions, then retry",
                image_path.display()
            )));
        }
        Ok(meta) if meta.file_type().is_symlink() => notes.push(format!(
            "Left {} alone: it is a symbolic link.",
            image_path.display()
        )),
        Ok(meta) if !meta.is_file() => notes.push(format!(
            "Left {} alone: it is not a regular file.",
            image_path.display()
        )),
        // An image that is present belongs to the user when its bytes differ, and needs no
        // write when it is the embedded image.
        Ok(_) => {}
    }
    Ok(notes)
}

/// Removes the Mentimeter entries and image that setup wrote in `folder`. Returns the lines
/// that name a file that was left alone.
pub fn remove(folder: &Path) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    for (name, expected) in [(ICONS_FILE, icons_value()), (COLORS_FILE, colors_value())] {
        let path = folder.join(name);
        match read_object(&path)? {
            JsonFile::Absent => {}
            JsonFile::Skipped(note) => notes.push(note),
            JsonFile::Obj(mut object) => {
                if object.remove_if_equals("mentimeter", &expected) {
                    write_object(&path, &object)?;
                }
            }
        }
    }
    let image_path = folder.join(IMAGE_FILE);
    if let Some(bytes) = read_regular(&image_path, &mut notes)?
        && bytes == ICON_PNG
    {
        std::fs::remove_file(&image_path).map_err(|error| {
            io::Error::other(format!(
                "Cannot remove {}: {error}. Check its permissions, then retry",
                image_path.display()
            ))
        })?;
    }
    Ok(notes)
}
