//! A directory of YAML files, one item each, reread when a file changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Something that is kept as one YAML file.
pub trait Item: Clone {
    type Error: std::fmt::Display;

    /// # Errors
    /// The file can't be read, or what it says is wrong.
    fn read(path: &Path) -> Result<Self, Self::Error>;

    /// Unique in its directory.
    fn id(&self) -> &str;
}

/// Ids name files and bus subjects.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[derive(Debug)]
pub struct Dir<T> {
    dir: PathBuf,
    files: BTreeMap<PathBuf, File<T>>,
}

#[derive(Debug)]
struct File<T> {
    /// Modification time and size when last read.
    stamp: (Option<SystemTime>, u64),
    /// The last version without errors.
    item: Option<T>,
    /// What is wrong with the file as it is now.
    error: Option<String>,
}

/// A file in a [`Dir`], also one that can't be used.
#[derive(Debug, Clone)]
pub struct Entry<T> {
    /// The item's id. For a file that never worked, its name.
    pub id: String,
    /// The version in use.
    pub item: Option<T>,
    pub error: Option<String>,
}

impl<T: Item> Dir<T> {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            files: BTreeMap::new(),
        }
    }

    /// Look for new, changed and removed files. Returns all items if there
    /// were any.
    ///
    /// A changed file with an error is logged, and its previous version stays
    /// in use. A missing directory is an empty one.
    ///
    /// # Errors
    /// The directory exists but can't be read.
    pub fn poll(&mut self) -> std::io::Result<Option<Vec<T>>> {
        let mut changed = false;
        let mut seen = Vec::new();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        for entry in entries.into_iter().flatten() {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
                continue;
            }
            // Gone since the listing: the next poll sees it as removed.
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            seen.push(path.clone());
            let stamp = (meta.modified().ok(), meta.len());
            if self.files.get(&path).is_some_and(|f| f.stamp == stamp) {
                continue;
            }
            changed = true;
            let previous = self.files.remove(&path).and_then(|f| f.item);
            let (item, error) = match T::read(&path) {
                Ok(item) => (Some(item), None),
                Err(e) => {
                    tracing::error!(
                        path = %path.display(),
                        error = %e,
                        keeping_previous = previous.is_some(),
                        "invalid file"
                    );
                    (previous, Some(e.to_string()))
                }
            };
            self.files.insert(path, File { stamp, item, error });
        }
        let before = self.files.len();
        self.files.retain(|path, _| seen.contains(path));
        changed |= self.files.len() != before;
        Ok(changed.then(|| self.items()))
    }

    /// The items in use, sorted by id. Of two with the same id, the first
    /// file wins.
    #[must_use]
    pub fn items(&self) -> Vec<T> {
        let mut items: BTreeMap<&str, &T> = BTreeMap::new();
        for (path, file) in &self.files {
            let Some(item) = &file.item else { continue };
            if items.contains_key(item.id()) {
                tracing::error!(path = %path.display(), id = item.id(), "id already in use");
                continue;
            }
            items.insert(item.id(), item);
        }
        items.into_values().cloned().collect()
    }

    /// All files, also those that can't be used, sorted by id.
    #[must_use]
    pub fn entries(&self) -> Vec<Entry<T>> {
        let mut entries: Vec<_> = self
            .files
            .iter()
            .map(|(path, file)| Entry {
                id: file.item.as_ref().map_or_else(
                    || {
                        let name = path.file_stem().unwrap_or_default();
                        name.to_string_lossy().into_owned()
                    },
                    |i| i.id().to_owned(),
                ),
                item: file.item.clone(),
                error: file.error.clone(),
            })
            .collect();
        // Stable: of two with the same id, the one in use stays first.
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        entries.dedup_by(|b, a| {
            let same = a.id == b.id;
            if same {
                a.error = Some("two files have this id".into());
            }
            same
        });
        entries
    }

    /// The text of the file `id` is in. `None` if there isn't one.
    ///
    /// # Errors
    /// The file can't be read.
    pub fn source(&self, id: &str) -> std::io::Result<Option<String>> {
        // Not just any path: `id` comes from outside.
        if !self.entries().iter().any(|e| e.id == id) {
            return Ok(None);
        }
        match std::fs::read_to_string(self.path(id)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The file `id` is in, or would be.
    fn path(&self, id: &str) -> PathBuf {
        self.files
            .iter()
            .find(|(_, f)| f.item.as_ref().is_some_and(|i| i.id() == id))
            .map_or_else(|| self.dir.join(format!("{id}.yaml")), |(p, _)| p.clone())
    }

    /// Write the item `id`, replacing the one there is. `id` must be safe as
    /// a file name. The next [`Self::poll`] returns it.
    ///
    /// # Errors
    /// The file can't be written.
    pub fn write(&mut self, id: &str, yaml: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(id);
        // The file has to appear whole, also if the power goes.
        let part = path.with_extension("part");
        std::fs::write(&part, yaml)?;
        std::fs::File::options()
            .write(true)
            .open(&part)?
            .sync_all()?;
        std::fs::rename(&part, &path)?;
        // Same size within the clock's resolution would look unchanged.
        if let Some(file) = self.files.get_mut(&path) {
            file.stamp = (None, 0);
        }
        Ok(())
    }

    /// Remove the item `id`. Returns whether there was one.
    ///
    /// # Errors
    /// The file can't be removed.
    pub fn remove(&mut self, id: &str) -> std::io::Result<bool> {
        match std::fs::remove_file(self.path(id)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}
