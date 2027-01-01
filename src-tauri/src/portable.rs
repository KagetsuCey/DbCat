use std::fs;
use std::path::{Path, PathBuf};

use crate::error::AppError;

pub const DATA_DIR_ENV: &str = "DBCAT_DATA_DIR";
pub const DATA_DIR_FLAG: &str = "--data-dir";

#[derive(Debug, Clone)]
pub struct PortablePaths {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub key_path: PathBuf,
    pub webview_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub is_debug: bool,
}

impl PortablePaths {
    pub fn from_root(root: PathBuf, is_debug: bool) -> Self {
        let root = if root.is_absolute() {
            root
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&root))
                .unwrap_or(root)
        };
        Self {
            db_path: root.join("dbcat.db"),
            key_path: root.join("vault.key"),
            webview_dir: root.join("webview"),
            logs_dir: root.join("logs"),
            tmp_dir: root.join("tmp"),
            root,
            is_debug,
        }
    }

    pub fn resolve() -> Result<Self, AppError> {
        let args: Vec<String> = std::env::args().collect();
        let env_dir = std::env::var_os(DATA_DIR_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self::resolve_with(&args, env_dir.as_deref())
    }

    pub fn resolve_with(args: &[String], env_override: Option<&Path>) -> Result<Self, AppError> {
        let is_debug = cfg!(debug_assertions);

        if let Some(cli_dir) = parse_data_dir_arg(args) {
            return Ok(Self::from_root(cli_dir, is_debug));
        }

        if let Some(env_dir) = env_override {
            return Ok(Self::from_root(env_dir.to_path_buf(), is_debug));
        }

        let default_root = if is_debug {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .ok_or_else(|| AppError::InvalidInput("Cannot resolve workspace root".into()))?
                .join(".dbcat-data")
        } else {
            let exe = std::env::current_exe()?;
            let exe_dir = exe
                .parent()
                .ok_or_else(|| AppError::InvalidInput("Cannot resolve executable parent dir".into()))?;
            exe_dir.join("data")
        };

        Ok(Self::from_root(default_root, is_debug))
    }

    pub fn ensure_dirs(&self) -> Result<(), AppError> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.webview_dir)?;
        fs::create_dir_all(&self.logs_dir)?;
        fs::create_dir_all(&self.tmp_dir)?;
        self.clear_tmp_dir()?;
        Ok(())
    }

    pub fn clear_tmp_dir(&self) -> Result<(), AppError> {
        if self.root.parent().is_none() || self.root.components().count() < 2 {
            return Err(AppError::InvalidInput(
                "Refusing to clear tmp directory under a filesystem root".into(),
            ));
        }
        if self.tmp_dir.parent() != Some(self.root.as_path())
            || self.tmp_dir.file_name().and_then(|n| n.to_str()) != Some("tmp")
        {
            return Err(AppError::InvalidInput(
                "Invalid portable tmp directory layout".into(),
            ));
        }
        if !self.tmp_dir.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.tmp_dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                fs::remove_file(&path).or_else(|_| fs::remove_dir(&path))?;
            } else if file_type.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

fn parse_data_dir_arg(args: &[String]) -> Option<PathBuf> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == DATA_DIR_FLAG {
            if let Some(val) = iter.next() {
                if !val.trim().is_empty() {
                    return Some(PathBuf::from(val));
                }
            }
        } else if let Some(val) = arg.strip_prefix("--data-dir=") {
            if !val.trim().is_empty() {
                return Some(PathBuf::from(val));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("dbcat-portable-{label}-{}", Uuid::new_v4()))
    }

    #[test]
    fn cli_flag_takes_precedence_over_env() {
        let args = vec![
            "dbcat".into(),
            "--data-dir".into(),
            "custom/cli-path".into(),
        ];
        let env = PathBuf::from("custom/env-path");
        let resolved = PortablePaths::resolve_with(&args, Some(&env)).unwrap();
        assert!(resolved.root.is_absolute());
        assert!(resolved.root.ends_with(Path::new("custom").join("cli-path")));
        assert_eq!(resolved.db_path, resolved.root.join("dbcat.db"));
        assert_eq!(resolved.webview_dir, resolved.root.join("webview"));
    }

    #[test]
    fn cli_equals_flag_works() {
        let args = vec!["dbcat".into(), "--data-dir=my-data".into()];
        let resolved = PortablePaths::resolve_with(&args, None).unwrap();
        assert!(resolved.root.is_absolute());
        assert!(resolved.root.ends_with("my-data"));
    }

    #[test]
    fn env_override_used_without_cli_flag() {
        let args = vec!["dbcat".into()];
        let env = PathBuf::from("env-data");
        let resolved = PortablePaths::resolve_with(&args, Some(&env)).unwrap();
        assert!(resolved.root.is_absolute());
        assert!(resolved.root.ends_with("env-data"));
    }

    #[test]
    fn ensure_dirs_creates_layout_and_clears_tmp() {
        let root = temp_dir("ensure");
        let paths = PortablePaths::from_root(root.clone(), true);
        paths.ensure_dirs().unwrap();

        assert!(paths.root.is_dir());
        assert!(paths.webview_dir.is_dir());
        assert!(paths.logs_dir.is_dir());
        assert!(paths.tmp_dir.is_dir());

        let stale_file = paths.tmp_dir.join("stale.tmp");
        let stale_dir = paths.tmp_dir.join("nested");
        fs::create_dir_all(&stale_dir).unwrap();
        fs::write(&stale_file, b"old").unwrap();
        fs::write(stale_dir.join("inner.tmp"), b"old").unwrap();

        paths.ensure_dirs().unwrap();
        assert!(fs::read_dir(&paths.tmp_dir).unwrap().next().is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
