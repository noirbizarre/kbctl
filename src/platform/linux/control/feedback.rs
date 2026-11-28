//! Fresh, bound sysfs feedback. LED reports are evidence, not an assertion about compositor internals.
use crate::{
    application::control::{Error, Feedback, Kind, Result},
    model::{
        input::{Incarnation, InputEndpoint, Metadata},
        observation::HostLock,
    },
};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(super) trait Files {
    fn entries(&self, root: &Path) -> io::Result<Vec<PathBuf>>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
    fn identity(&self, path: &Path) -> io::Result<Incarnation>;
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
}
pub(super) struct SystemFiles;
impl Files for SystemFiles {
    fn entries(&self, root: &Path) -> io::Result<Vec<PathBuf>> {
        fs::read_dir(root)?
            .map(|entry| entry.map(|e| e.path()))
            .collect()
    }
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }
    fn identity(&self, path: &Path) -> io::Result<Incarnation> {
        let m = fs::metadata(path)?;
        Ok(Incarnation {
            device: m.dev(),
            inode: m.ino(),
        })
    }
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = vec![];
        fs::File::open(path)?.take(65).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}
struct Source {
    entry: PathBuf,
    canonical: PathBuf,
    input: PathBuf,
    led_id: Incarnation,
    input_id: Incarnation,
}
pub(super) struct Set<F: Files> {
    files: F,
    sources: Vec<Source>,
}
pub(super) fn led_code(lock: HostLock) -> u16 {
    match lock {
        HostLock::Caps => 1,
        HostLock::Num => 0,
        HostLock::Scroll => 2,
    }
}
fn led_name(lock: HostLock) -> &'static str {
    match lock {
        HostLock::Caps => "capslock",
        HostLock::Num => "numlock",
        HostLock::Scroll => "scrolllock",
    }
}

impl<F: Files> Set<F> {
    pub(super) fn discover(
        files: F,
        root: &Path,
        endpoints: &[InputEndpoint],
        lock: HostLock,
    ) -> Result<Self> {
        let entries = files.entries(root).map_err(|e| {
            let missing = e.kind() == io::ErrorKind::NotFound;
            let mut error = Error::io("enumerate LED feedback", root.display().to_string(), e);
            if missing {
                error.kind = Kind::Unsupported;
            }
            error
        })?;
        let mut sources = vec![];
        for endpoint in endpoints {
            let d = &endpoint.descriptor;
            if d.capabilities
                .events
                .known()
                .is_some_and(|events| !events.contains(&17))
            {
                continue;
            }
            let codes = match d.capabilities.codes.get(&17) {
                Some(Metadata::Known(codes)) => codes,
                _ => {
                    return Err(Error::new(
                        Kind::Unknown,
                        "establish lock feedback support",
                        d.key.0.display().to_string(),
                        "indicator capabilities are missing or failed",
                    ));
                }
            };
            if !codes.contains(&led_code(lock)) {
                continue;
            }
            let input = d.key.0.parent().ok_or_else(|| {
                Error::new(
                    Kind::BindingChanged,
                    "resolve input parent",
                    d.key.0.display().to_string(),
                    "no input parent",
                )
            })?;
            if sources.iter().any(|s: &Source| s.input == input) {
                continue;
            }
            let input_name = input.file_name().and_then(|s| s.to_str()).ok_or_else(|| {
                Error::new(
                    Kind::BindingChanged,
                    "resolve input name",
                    input.display().to_string(),
                    "input parent has no usable kernel name",
                )
            })?;
            let name = format!("{input_name}::{}", led_name(lock));
            let matched: Vec<_> = entries
                .iter()
                .filter(|p| p.file_name().and_then(|s| s.to_str()) == Some(name.as_str()))
                .collect();
            if matched.len() != 1 {
                return Err(Error::new(
                    if matched.is_empty() {
                        Kind::Unsupported
                    } else {
                        Kind::AmbiguousTarget
                    },
                    "bind lock feedback",
                    input.display().to_string(),
                    format!(
                        "expected one associated {name} LED-class entry, found {}",
                        matched.len()
                    ),
                ));
            }
            let entry = matched[0];
            let canonical = files
                .canonicalize(entry)
                .map_err(|e| Error::io("resolve LED binding", entry.display().to_string(), e))?;
            if canonical.parent() != Some(input) {
                return Err(Error::new(
                    Kind::BindingChanged,
                    "bind LED to input",
                    entry.display().to_string(),
                    "LED does not belong to the exact discovered input parent",
                ));
            }
            let led_id = files
                .identity(&canonical)
                .map_err(|e| Error::io("identify LED", canonical.display().to_string(), e))?;
            let input_id = files
                .identity(input)
                .map_err(|e| Error::io("identify input parent", input.display().to_string(), e))?;
            let maximum = number(&files, &canonical.join("max_brightness"))?;
            if maximum != 1 {
                return Err(Error::new(
                    Kind::Unsupported,
                    "establish binary LED feedback",
                    canonical.display().to_string(),
                    "input LED max_brightness is not one",
                ));
            }
            sources.push(Source {
                entry: entry.to_path_buf(),
                canonical,
                input: input.into(),
                led_id,
                input_id,
            });
        }
        if sources.is_empty() {
            return Err(Error::new(
                Kind::Unsupported,
                "find lock feedback",
                root.display().to_string(),
                "no associated supported lock feedback is available",
            ));
        }
        let set = Self { files, sources };
        set.validate()?;
        Ok(set)
    }
    pub(super) fn info(&self) -> Vec<Feedback> {
        self.sources
            .iter()
            .map(|s| Feedback {
                path: s.entry.join("brightness"),
                input_syspath: s.input.clone(),
            })
            .collect()
    }
    pub(super) fn contains(&self, endpoint: &InputEndpoint) -> bool {
        self.sources
            .iter()
            .any(|s| Some(s.input.as_path()) == endpoint.descriptor.key.0.parent())
    }
    fn validate(&self) -> Result<()> {
        for source in &self.sources {
            let canonical = self
                .files
                .canonicalize(&source.entry)
                .map_err(|e| binding_io(&source.entry, e))?;
            let led = self
                .files
                .identity(&source.canonical)
                .map_err(|e| binding_io(&source.canonical, e))?;
            let input = self
                .files
                .identity(&source.input)
                .map_err(|e| binding_io(&source.input, e))?;
            if canonical != source.canonical || led != source.led_id || input != source.input_id {
                return Err(Error::new(
                    Kind::BindingChanged,
                    "revalidate feedback",
                    source.entry.display().to_string(),
                    "LED/input attachment changed; feedback set is not silently reduced",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn read(&self) -> Result<bool> {
        self.validate()?;
        let mut result = None;
        for source in &self.sources {
            let n = number(&self.files, &source.canonical.join("brightness"))?;
            if n > 1 {
                return Err(Error::new(
                    Kind::Unknown,
                    "decode binary feedback",
                    source.entry.display().to_string(),
                    "brightness is not zero or one",
                ));
            }
            let value = n == 1;
            if result.is_some_and(|old| old != value) {
                return Err(Error::new(
                    Kind::Disagreement,
                    "read agreed seat feedback",
                    source.entry.display().to_string(),
                    "associated input indicators disagree",
                ));
            }
            result = Some(value);
        }
        self.validate()?;
        Ok(result.expect("discovery requires a nonempty feedback set"))
    }
}
fn number(files: &impl Files, path: &Path) -> Result<u32> {
    let bytes = files
        .read(path)
        .map_err(|e| Error::io("read fresh LED feedback", path.display().to_string(), e))?;
    if bytes.len() > 64 || !bytes.ends_with(b"\n") {
        return Err(Error::new(
            Kind::Unknown,
            "decode LED feedback",
            path.display().to_string(),
            "expected complete bounded newline-terminated integer",
        ));
    }
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| {
            Error::new(
                Kind::Unknown,
                "decode LED feedback",
                path.display().to_string(),
                "malformed brightness value",
            )
        })
}
fn binding_io(path: &Path, error: io::Error) -> Error {
    let mut result = Error::io(
        "revalidate feedback attachment",
        path.display().to_string(),
        error,
    );
    if result.kind == Kind::Device {
        result.kind = Kind::BindingChanged;
    }
    result
}

#[cfg(test)]
mod tests;
