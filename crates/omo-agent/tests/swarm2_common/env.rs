use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

pub struct TestEnv {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<OsString>)>,
    pub root: PathBuf,
    pub cwd: PathBuf,
    pub logs: PathBuf,
}

impl TestEnv {
    pub fn new(tag: &str) -> Self {
        Self::create(tag, false)
    }

    pub fn with_do_not_track(tag: &str) -> Self {
        Self::create(tag, true)
    }

    fn create(tag: &str, do_not_track: bool) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let keys = [
            "HOME",
            "USERPROFILE",
            "OMO_HOME",
            "OMO_CODE_HOME",
            "OMO_PLUGINS_DIR",
            "OMO_LOG",
            "DO_NOT_TRACK",
            "OMO_ALLOW_OUTSIDE_WORKSPACE",
            "OMO_TRUST_WORKSPACE",
            "OMO_STRICT_READ_ONLY",
            "OPENROUTER_API_KEY",
            "OMO_OPENROUTER_API_KEY",
            "OPENCODE_API_KEY",
            "OMO_OPENCODE_API_KEY",
        ];
        let saved: Vec<(&'static str, Option<OsString>)> =
            keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        for key in keys {
            std::env::remove_var(key);
        }
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "omo-swarm2-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("omo-home");
        let code = root.join("omo-code");
        let cwd = root.join("ws");
        let logs = code.join("logs");
        let profile = root.join("profile");
        for dir in [&home, &code, &cwd, &logs, &profile] {
            std::fs::create_dir_all(dir).expect("create temp dir");
        }
        std::env::set_var("HOME", &profile);
        std::env::set_var("USERPROFILE", &profile);
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::env::set_var("OMO_PLUGINS_DIR", root.join("plugins"));
        std::env::set_var("OMO_LOG", "debug");
        if do_not_track {
            std::env::set_var("DO_NOT_TRACK", "1");
        }
        omo_core::logging::init_in(&logs);
        Self {
            _lock: lock,
            saved,
            root,
            cwd,
            logs,
        }
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
