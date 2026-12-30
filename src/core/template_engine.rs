//! Saved templates. Each one is a TOML file, and its filename is its name.

use std::{
    fs, io,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;

use super::{
    folder_engine::FolderTemplate, kit_template::KitTemplate, naming_engine::Template,
    nfo_engine::NfoTemplate, query::natural_order,
};
use crate::utils::{filesystem, validation::filename_problem};

/// The template that is always there. It is not a file.
pub const BUILT_IN: &str = "RUMBLE default";
const EXTENSION: &str = "toml";

#[derive(Debug, Error)]
pub enum TemplateError {
    #[error("a name can't be empty")]
    EmptyName,
    #[error("this name can't be used: {0}")]
    BadName(String),
    #[error("there is already a template named “{0}”")]
    Exists(String),
    #[error("the template “{0}” is not there any more")]
    Missing(String),
    #[error("the template “{name}” can't be understood: {error}")]
    Invalid { name: String, error: toml::de::Error },
    #[error("the template could not be written: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("the template folder could not be used: {0}")]
    Disk(#[from] io::Error),
}

type Result<T> = std::result::Result<T, TemplateError>;

/// The templates of one kind, in a folder of their own.
#[derive(Debug, Clone)]
pub struct TemplateStore<T> {
    folder: PathBuf,
    /// Names of the templates that are not files.
    built_in: Vec<&'static str>,
    kind: PhantomData<T>,
}

impl TemplateStore<Template> {
    pub fn naming(templates_dir: &Path) -> Self {
        Self::new(templates_dir.join("naming"), vec![BUILT_IN])
    }

    /// Loads a saved template, or the built-in one by its name.
    pub fn load_or_built_in(&self, name: &str) -> Result<Template> {
        if is_built_in(name) { Ok(Template::default()) } else { self.load(name) }
    }
}

impl TemplateStore<FolderTemplate> {
    pub fn folders(templates_dir: &Path) -> Self {
        let names = FolderTemplate::built_in().into_iter().map(|(name, _)| name).collect();
        Self::new(templates_dir.join("folders"), names)
    }

    /// Loads a saved template, or a built-in one by its name.
    pub fn load_or_built_in(&self, name: &str) -> Result<FolderTemplate> {
        let built_in = FolderTemplate::built_in().into_iter().find(|(other, _)| *other == name);
        built_in.map_or_else(|| self.load(name), |(_, template)| Ok(template))
    }
}

impl TemplateStore<NfoTemplate> {
    pub fn nfo(templates_dir: &Path) -> Self {
        Self::new(templates_dir.join("nfo"), Vec::new())
    }
}

impl TemplateStore<KitTemplate> {
    pub fn kits(templates_dir: &Path) -> Self {
        Self::new(templates_dir.join("kits"), Vec::new())
    }
}

impl<T: Serialize + DeserializeOwned> TemplateStore<T> {
    fn new(folder: PathBuf, built_in: Vec<&'static str>) -> Self {
        Self { folder, built_in, kind: PhantomData }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Names of the templates that can't be changed.
    pub fn built_in(&self) -> &[&'static str] {
        &self.built_in
    }

    /// Names of the saved templates. An empty list when there is no folder yet.
    pub fn list(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|extension| extension == EXTENSION)
                && let Some(name) = path.file_stem().and_then(|name| name.to_str())
            {
                names.push(name.to_owned());
            }
        }
        names.sort_by(|a, b| natural_order(&a.to_lowercase(), &b.to_lowercase()));
        Ok(names)
    }

    pub fn load(&self, name: &str) -> Result<T> {
        let text = fs::read_to_string(self.path(name)).map_err(|error| missing(name, error))?;
        toml::from_str(&text).map_err(|error| TemplateError::Invalid { name: name.into(), error })
    }

    /// Saves under a name that is not in use. Returns the name as stored.
    pub fn create(&self, name: &str, template: &T) -> Result<String> {
        let name = self.free_name(name, None)?;
        self.write(&name, template)?;
        Ok(name)
    }

    /// Whether [`create`](Self::create) would accept this name.
    pub fn check_name(&self, name: &str) -> Result<()> {
        self.free_name(name, None).map(drop)
    }

    /// Saves over a template that exists.
    pub fn replace(&self, name: &str, template: &T) -> Result<()> {
        if !self.path(name).is_file() {
            return Err(TemplateError::Missing(name.to_owned()));
        }
        self.write(name, template)
    }

    /// Copies a template. The new name is the old one with "copy" added.
    pub fn duplicate(&self, name: &str, template: &T) -> Result<String> {
        let names = (1..).map(|number| match number {
            1 => format!("{name} copy"),
            _ => format!("{name} copy {number}"),
        });
        for candidate in names {
            match self.create(&candidate, template) {
                Err(TemplateError::Exists(_)) => {}
                result => return result,
            }
        }
        unreachable!("there is always another number")
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<String> {
        let to = self.free_name(to, Some(from))?;
        if to != from {
            renamore::rename_exclusive_fallback(self.path(from), self.path(&to)).map_err(
                |error| match error.kind() {
                    io::ErrorKind::AlreadyExists => TemplateError::Exists(to.clone()),
                    _ => missing(from, error),
                },
            )?;
        }
        Ok(to)
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        fs::remove_file(self.path(name)).map_err(|error| missing(name, error))
    }

    fn write(&self, name: &str, template: &T) -> Result<()> {
        let text = toml::to_string_pretty(template)?;
        Ok(filesystem::write_atomic(&self.path(name), text.as_bytes())?)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.{EXTENSION}"))
    }

    fn free_name(&self, name: &str, renaming: Option<&str>) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TemplateError::EmptyName);
        }
        if let Some(problem) = filename_problem(&format!("{name}.{EXTENSION}")) {
            return Err(TemplateError::BadName(problem.trim_end_matches('.').to_lowercase()));
        }
        let lower = name.to_lowercase();
        let taken = self
            .list()?
            .iter()
            .any(|other| Some(other.as_str()) != renaming && other.to_lowercase() == lower);
        if taken || self.built_in.iter().any(|other| other.eq_ignore_ascii_case(name)) {
            return Err(TemplateError::Exists(name.to_owned()));
        }
        Ok(name.to_owned())
    }
}

pub fn is_built_in(name: &str) -> bool {
    name.eq_ignore_ascii_case(BUILT_IN)
}

fn missing(name: &str, error: io::Error) -> TemplateError {
    match error.kind() {
        io::ErrorKind::NotFound => TemplateError::Missing(name.to_owned()),
        _ => TemplateError::Disk(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_can_be_managed() {
        let dir = tempfile::tempdir().unwrap();
        let store = TemplateStore::naming(dir.path());
        assert!(store.list().unwrap().is_empty());
        let mut template = Template::default();
        template.rules.truncate(1);

        assert_eq!(store.create(" Trap ", &template).unwrap(), "Trap");
        assert_eq!(store.load("Trap").unwrap(), template);
        for (name, wanted) in
            [("", "empty"), ("TRAP", "already"), ("a/b", "can't be used"), (BUILT_IN, "already")]
        {
            let error = store.create(name, &template).unwrap_err().to_string();
            assert!(error.contains(wanted), "{name}: {error}");
        }
        assert_eq!(store.duplicate("Trap", &template).unwrap(), "Trap copy");
        assert_eq!(store.duplicate("Trap", &template).unwrap(), "Trap copy 2");
        assert_eq!(store.duplicate(BUILT_IN, &template).unwrap(), "RUMBLE default copy");
        assert!(matches!(store.rename("Trap copy", "trap"), Err(TemplateError::Exists(_))));
        assert_eq!(store.rename("Trap copy", "TRAP COPY").unwrap(), "TRAP COPY");
        store.delete("Trap copy 2").unwrap();
        assert_eq!(store.list().unwrap(), ["RUMBLE default copy", "Trap", "TRAP COPY"]);

        store.replace("Trap", &Template::default()).unwrap();
        assert_eq!(store.load("Trap").unwrap(), Template::default());
        assert!(matches!(store.replace("New", &template), Err(TemplateError::Missing(_))));
        fs::write(store.path("Broken"), "rules = 3").unwrap();
        assert!(matches!(store.load("Broken"), Err(TemplateError::Invalid { .. })));
        assert_eq!(store.load_or_built_in(BUILT_IN).unwrap(), Template::default());
    }
}
