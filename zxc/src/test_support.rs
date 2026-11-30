use std::fs::{create_dir_all, write};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

/// Temporary directory removed on drop.
pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zxc_test_{label}_{pid}_{nanos}_{id}",
            pid = std::process::id()
        ));
        create_dir_all(&path).unwrap_or_else(|e| {
            panic!("test dir create {}: {e}", path.display())
        });
        Self { path }
    }

    pub fn with_history(label: &str) -> io::Result<Self> {
        let dir = Self::new(label);
        history_fixture(dir.path())?;
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn history(&self) -> PathBuf {
        self.path.join("history")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn history_fixture(root: &Path) -> io::Result<()> {
    let history = root.join("history");
    create_dir_all(&history)?;

    for i in 1..=10 {
        let session = history.join(i.to_string());
        let addons = session.join("addons");
        let websocket = session.join("websocket");
        create_dir_all(&addons)?;
        create_dir_all(&websocket)?;
        write(
            session.join(format!("{i}.req")),
            format!("original_{i}\n"),
        )?;

        for j in 1..=i {
            let repeater = session.join(format!("r-{j}"));
            create_dir_all(&repeater)?;
            write(
                repeater.join("rep.req"),
                format!("repeater_{j}\n"),
            )?;

            let ws_repeater = websocket.join(format!("r-ws-{j}"));
            create_dir_all(&ws_repeater)?;
            write(
                ws_repeater.join(format!("{i}.wreq")),
                format!("repeater_websocket_{j}\n"),
            )?;

            write(
                addons.join(format!("q-{j}.req")),
                format!("sqlmap_{j}\n"),
            )?;
            write(
                addons.join(format!("z-{j}.req")),
                format!("ffuf_{j}\n"),
            )?;
        }

        write(
            websocket.join(format!("{i}.wreq")),
            format!("websocket_{i}\n"),
        )?;
    }

    write(history.join("1/websocket/1.wreq"), b"test")?;

    Ok(())
}
