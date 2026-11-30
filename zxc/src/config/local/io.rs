use std::fs::{self, read_to_string};
use std::path::Path;

use crate::config::*;

/// Writes the local config for the session.
pub fn write_local_config(
    should_attach: bool,
    new_config: ProxyArgs,
) -> Option<ProxyArgs> {
    write_local_config_at(
        Path::new(CONFIG_FILE_NAME),
        should_attach,
        new_config,
    )
}

fn write_local_config_at(
    path: &Path,
    should_attach: bool,
    new_config: ProxyArgs,
) -> Option<ProxyArgs> {
    let config = if should_attach {
        let merged = match fs::read_to_string(path) {
            Ok(contents) => match toml::from_str::<ProxyArgs>(&contents) {
                Ok(old_config) => new_config + old_config,
                Err(e) => {
                    eprintln!("toml parse old config| {}", e);
                    new_config
                }
            },
            Err(e) => {
                eprintln!("read old config| {}", e);
                new_config
            }
        };
        merged.sanitize()
    } else {
        new_config.sanitize()
    };

    match &config {
        Some(config) => write_config(path, config),
        None if should_attach && path.exists() => {
            // An explicit default (`-p 8080`, `--listen 127.0.0.1`) must
            // clear the stored non-default, even though defaults are
            // never written.
            if let Err(e) = fs::write(path, "") {
                eprintln!("write config| {}", e);
            }
        }
        None => {}
    }

    config
}

fn write_config(path: &Path, config: &ProxyArgs) {
    match toml::to_string(config) {
        Ok(serialized) => {
            if let Err(e) = fs::write(path, serialized) {
                eprintln!("write config| {}", e);
            }
        }
        Err(e) => {
            eprintln!("toml parse final config| {}", e);
        }
    }
}

/// Reads and parses the local config file.
pub fn parse_local_config() -> Result<ProxyArgs, ConfigError> {
    let contents = read_to_string(CONFIG_FILE_NAME)?;
    Ok(toml::from_str::<ProxyArgs>(&contents)?)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn config_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zxc-config-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join(CONFIG_FILE_NAME)
    }

    #[test]
    fn test_write_local_config_defaults_not_written() {
        let path = config_path("defaults");
        let result = write_local_config_at(
            &path,
            false,
            ProxyArgs {
                listen: Some(crate::core::constants::DEFAULT_LISTEN),
                port: Some(crate::core::constants::DEFAULT_PORT),
                ..Default::default()
            },
        );
        assert!(result.is_none());
        assert!(!path.exists());
    }

    #[test]
    fn test_write_local_config_non_defaults_written() {
        let path = config_path("non-defaults");
        let result = write_local_config_at(
            &path,
            false,
            ProxyArgs {
                port: Some(9090),
                ..Default::default()
            },
        );
        assert_eq!(result.and_then(|config| config.port), Some(9090));
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("port = 9090"));
    }

    #[test]
    fn test_attach_updates_port_and_keeps_stored_options() {
        let path = config_path("attach-update");
        fs::write(
            &path,
            "port = 9090\nincluded_domains = [\"example.com\"]\nno_ws = true\n",
        )
        .unwrap();

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(9091),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(result.port, Some(9091));
        assert_eq!(
            result.included_domains,
            Some(vec!["example.com".to_string()])
        );
        assert_eq!(result.no_ws, Some(true));

        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("port = 9091"));
        assert!(written.contains("included_domains = [\"example.com\"]"));
        assert!(written.contains("no_ws = true"));
    }

    #[test]
    fn test_attach_explicit_default_resets_stored_port() {
        let path = config_path("attach-default-port");
        fs::write(&path, "port = 9090\n").unwrap();

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(crate::core::constants::DEFAULT_PORT),
                ..Default::default()
            },
        );

        assert!(result.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn test_attach_explicit_default_keeps_other_options() {
        let path = config_path("attach-default-port-with-options");
        fs::write(
            &path,
            "port = 9090\nincluded_domains = [\"example.com\"]\n",
        )
        .unwrap();

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(crate::core::constants::DEFAULT_PORT),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(result.port, None);
        assert_eq!(
            result.included_domains,
            Some(vec!["example.com".to_string()])
        );

        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("port"));
        assert!(written.contains("included_domains = [\"example.com\"]"));
    }

    #[test]
    fn test_attach_explicit_default_resets_stored_listen() {
        let path = config_path("attach-default-listen");
        fs::write(&path, "listen = \"0.0.0.0\"\n").unwrap();

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                listen: Some(crate::core::constants::DEFAULT_LISTEN),
                ..Default::default()
            },
        );

        assert!(result.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn test_attach_writes_new_values_when_no_file_exists() {
        let path = config_path("attach-missing-file");

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(9091),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(result.port, Some(9091));
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("port = 9091"));
    }

    #[test]
    fn test_attach_default_only_does_not_create_file() {
        let path = config_path("attach-missing-file-default");

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(crate::core::constants::DEFAULT_PORT),
                ..Default::default()
            },
        );

        assert!(result.is_none());
        assert!(!path.exists());
    }

    #[test]
    fn test_attach_malformed_file_uses_cli_values() {
        let path = config_path("attach-malformed");
        fs::write(&path, "port = [").unwrap();

        let result = write_local_config_at(
            &path,
            true,
            ProxyArgs {
                port: Some(9091),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(result.port, Some(9091));
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("port = 9091"));
    }
}
