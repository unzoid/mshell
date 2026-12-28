use anyhow::{Context, Result};
use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("no LocalAppData")?)
            .join("Glass Shell")
            .join("shell.json"),
    )
}

fn read(path: &Path) -> Result<Map<String, Value>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn load() -> Result<bool> {
    let prefs = read(&path()?)?;
    if !prefs.contains_key("right_click") {
        let _ = save(true);
    }
    Ok(prefs
        .get("right_click")
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

pub fn save(enabled: bool) -> Result<()> {
    write(&path()?, enabled)
}

fn write(path: &Path, enabled: bool) -> Result<()> {
    let mut prefs = read(path)?;
    prefs.insert("right_click".into(), Value::Bool(enabled));
    let dir = path.parent().context("missing preferences directory")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, &prefs)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_other_settings_and_refuses_to_replace_invalid_json() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("shell.json");
        fs::write(&path, r#"{"dock":{"hidden":true}}"#)?;
        for on in [false, true] {
            write(&path, on)?;
            let settings = read(&path)?;
            assert_eq!(settings["right_click"], on);
            assert_eq!(settings["dock"]["hidden"], true);
        }
        fs::write(&path, "{")?;
        assert!(write(&path, false).is_err());
        assert_eq!(fs::read_to_string(path)?, "{");
        Ok(())
    }
}
