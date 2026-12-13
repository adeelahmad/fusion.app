//! `os.environ`: the variables in the order the process got them (settings later in that order win).
//! On Windows, whose names ignore case, Python keeps them in upper case (`os.environ["Path"]` is
//! PATH's): so does this, there.
//!
//! The rename (ADR-026, [`crate::brand`]): each FUSION_X the process got is also held as PYTTS_X,
//! moved last, so whatever reads PYTTS_X sees the new name's value and wins over an older PYTTS_X or
//! WFT__BATCH__X. A variable set or removed here by its old name takes its new name's twin with it,
//! so a value the program sets (a home for a test, `--debug` for a child) can't be undone by a FUSION_X
//! it was started with.

use std::collections::HashMap;

use crate::brand;

/// The environment as `os.environ` holds it.
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: Vec<(String, String)>,
    index: HashMap<String, usize>,
}

impl Env {
    /// The process's environment. A name given twice keeps its first value, as Python's does; each
    /// FUSION_X is PYTTS_X too, last.
    pub fn process() -> Env {
        let mut env = Env::default();
        for (k, v) in std::env::vars_os() {
            let k = k.to_string_lossy().into_owned();
            #[cfg(windows)]
            let k = k.to_uppercase();
            if !env.index.contains_key(&k) {
                env.index.insert(k.clone(), env.vars.len());
                env.vars.push((k, v.to_string_lossy().into_owned()));
            }
        }
        env.mirrored()
    }

    /// Each FUSION_X held as PYTTS_X too, moved last (what [`Env::process`] does to the process's).
    pub fn mirrored(mut self) -> Env {
        let twins: Vec<(String, String)> = self
            .vars
            .iter()
            .filter(|(k, _)| k.starts_with(brand::ENV))
            .flat_map(|(k, v)| brand::twin(k).into_iter().map(move |t| (t, v.clone())))
            .collect();
        for (k, v) in twins {
            self.drop_one(&k);
            self.put(&k, &v);
        }
        self
    }

    /// Just these variables of the process's environment, for a call that reads no others (a
    /// PYTTS_X its FUSION_X's value when that's set).
    pub fn only(keys: &[&str]) -> Env {
        let mut env = Env::default();
        for key in keys {
            let new = brand::twin(key)
                .into_iter()
                .filter(|t| t.starts_with(brand::ENV))
                .find_map(std::env::var_os);
            if let Some(v) = new.or_else(|| std::env::var_os(key)) {
                env.put(key, &v.to_string_lossy());
            }
        }
        env
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        #[cfg(windows)]
        let key = &key.to_uppercase();
        self.index.get(key).map(|&i| self.vars[i].1.as_str())
    }

    /// `os.environ[key] = value`: a variable already set keeps its place. Set by its old name
    /// (PYTTS_X), its new name (FUSION_X) goes; set by its new name, the old one is set too, last.
    pub fn set(&mut self, key: &str, value: &str) {
        self.put(key, value);
        if key.starts_with(brand::ENV) {
            for t in brand::twin(key) {
                self.drop_one(&t);
                self.put(&t, value);
            }
        } else {
            for t in brand::twin(key) {
                self.drop_one(&t);
            }
        }
    }

    /// `os.environ.pop(key, None)`, its other name's with it.
    pub fn remove(&mut self, key: &str) {
        self.drop_one(key);
        for t in brand::twin(key) {
            self.drop_one(&t);
        }
    }

    /// Set without its twin (the rename's rules apply in [`Env::set`]).
    pub(crate) fn put(&mut self, key: &str, value: &str) {
        #[cfg(windows)]
        let key = &key.to_uppercase();
        match self.index.get(key) {
            Some(&i) => self.vars[i].1 = value.to_string(),
            None => {
                self.index.insert(key.to_string(), self.vars.len());
                self.vars.push((key.to_string(), value.to_string()));
            }
        }
    }

    fn drop_one(&mut self, key: &str) {
        #[cfg(windows)]
        let key = &key.to_uppercase();
        if let Some(i) = self.index.remove(key) {
            self.vars.remove(i);
            for v in self.index.values_mut() {
                if *v > i {
                    *v -= 1;
                }
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// `os.environ.get(key) or ...`: unset and empty are the same.
    pub fn non_empty(&self, key: &str) -> Option<&str> {
        self.get(key).filter(|v| !v.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        let mut e = Env::default();
        for (k, v) in pairs {
            e.put(k, v);
        }
        e
    }

    fn keys(e: &Env) -> Vec<&str> {
        e.iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn fusion_x_is_pytts_x_too_last() {
        let e = env(&[
            ("FUSION_LOG_LEVEL", "debug"),
            ("PYTTS_LOG_LEVEL", "info"),
            ("WFT__BATCH__LOG_LEVEL", "warning"),
            ("HOME", "/h"),
        ])
        .mirrored();
        assert_eq!(
            keys(&e),
            [
                "FUSION_LOG_LEVEL",
                "WFT__BATCH__LOG_LEVEL",
                "HOME",
                "PYTTS_LOG_LEVEL"
            ]
        );
        assert_eq!(e.get("PYTTS_LOG_LEVEL"), Some("debug"));
        assert_eq!(e.get("FUSION_LOG_LEVEL"), Some("debug"));
        // nothing to mirror: the order stays the process's
        let plain = env(&[("PYTTS_X", "1"), ("WFT__BATCH__X", "2")]).mirrored();
        assert_eq!(keys(&plain), ["PYTTS_X", "WFT__BATCH__X"]);
        // set to nothing is set
        assert_eq!(env(&[("FUSION_X", "")]).mirrored().get("PYTTS_X"), Some(""));
    }

    #[test]
    fn fusion_x_wins_in_the_settings() -> crate::Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| crate::path::os_error(&e, "env test"))?;
        let home = crate::path::PurePath::new(&dir.to_string_lossy());
        let paths = crate::Paths {
            home: home.clone(),
            root: home,
        };
        let flags = pycompat::Py::Dict(pycompat::Dict::new());
        let level = |e: &Env| -> crate::Result<String> {
            let (cfg, _) = crate::settings::load(&flags, None, &paths, e)?;
            Ok(cfg.get("log_level").to_str())
        };
        for order in [
            [
                ("FUSION_LOG_LEVEL", "debug"),
                ("PYTTS_LOG_LEVEL", "info"),
                ("WFT__BATCH__LOG_LEVEL", "error"),
            ],
            [
                ("PYTTS_LOG_LEVEL", "info"),
                ("WFT__BATCH__LOG_LEVEL", "error"),
                ("FUSION_LOG_LEVEL", "debug"),
            ],
        ] {
            assert_eq!(level(&env(&order).mirrored())?, "debug");
        }
        // without FUSION_, the later of the other two, as before
        let old = env(&[
            ("PYTTS_LOG_LEVEL", "info"),
            ("WFT__BATCH__LOG_LEVEL", "error"),
        ]);
        assert_eq!(level(&old.mirrored())?, "error");
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn set_by_either_name() {
        let mut e = env(&[("FUSION_HOME", "/user"), ("PATH", "/bin")]).mirrored();
        e.set("PYTTS_HOME", "/test");
        assert_eq!(e.get("PYTTS_HOME"), Some("/test"));
        assert_eq!(e.get("FUSION_HOME"), None);
        assert_eq!(crate::brand::home(&e).to_string(), "/test");
        e.set("FUSION_DEBUG", "1");
        assert_eq!(e.get("PYTTS_DEBUG"), Some("1"));
        assert_eq!(keys(&e).last(), Some(&"PYTTS_DEBUG"));
        e.remove("PYTTS_DEBUG");
        assert_eq!((e.get("PYTTS_DEBUG"), e.get("FUSION_DEBUG")), (None, None));
        // a variable already set keeps its place (os.environ's order)
        let mut o = env(&[("PYTTS_A", "1"), ("PYTTS_B", "2")]);
        o.set("PYTTS_A", "3");
        assert_eq!(keys(&o), ["PYTTS_A", "PYTTS_B"]);
        assert_eq!(o.get("PYTTS_A"), Some("3"));
    }
}
