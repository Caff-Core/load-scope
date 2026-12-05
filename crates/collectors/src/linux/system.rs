//! Startup apps and system services (AC-008), read-only: XDG autostart entries and systemd units
//! over D-Bus. Where systemd or a bus is absent the reason is reported instead of an empty list.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use zbus::{Connection, OwnedObjectPath};

use monitor_core::Reading;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupState {
    Enabled,
    /// `Hidden=true` or `X-GNOME-Autostart-enabled=false`.
    Disabled,
    /// `OnlyShowIn`/`NotShowIn` excludes the current desktop.
    OtherDesktop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartupApp {
    /// File name, e.g. `org.gnome.Evolution-alarm-notify.desktop`.
    pub file: Arc<str>,
    pub name: Arc<str>,
    pub command: Arc<str>,
    pub scope: Scope,
    /// A user entry with the same file name replaces the system one.
    pub overrides_system: bool,
    pub state: StartupState,
}

/// Unlocalized keys of the `[Desktop Entry]` group.
fn desktop_entry(text: &str) -> Option<HashMap<&str, &str>> {
    let mut in_entry = false;
    let mut found = false;
    let mut keys = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            found |= in_entry;
        } else if in_entry
            && let Some((k, v)) = line.split_once('=')
            && !k.contains('[')
        {
            keys.insert(k.trim(), v.trim());
        }
    }
    found.then_some(keys)
}

/// `$XDG_CONFIG_HOME/autostart` and each `$XDG_CONFIG_DIRS/autostart`, most important first.
pub fn autostart_dirs() -> (Option<PathBuf>, Vec<PathBuf>) {
    let user = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("autostart"));
    let system = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into())
        .split(':')
        .filter(|d| d.starts_with('/'))
        .map(|d| Path::new(d).join("autostart"))
        .collect();
    (user, system)
}

/// Autostart entries as the session sees them: a user entry hides a system entry with the same
/// file name, and earlier system directories win over later ones.
pub fn startup_apps(user: Option<&Path>, system: &[PathBuf], desktops: &[&str]) -> Vec<StartupApp> {
    let mut seen: HashMap<String, (Scope, PathBuf)> = HashMap::new();
    let mut overridden = Vec::new();
    let dirs = user
        .map(|u| (Scope::User, u.to_path_buf()))
        .into_iter()
        .chain(system.iter().map(|s| (Scope::System, s.clone())));
    for (scope, dir) in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".desktop") {
                continue;
            }
            match seen.get(&file) {
                Some((Scope::User, _)) if scope == Scope::System => overridden.push(file),
                Some(_) => {}
                None => {
                    seen.insert(file, (scope, e.path()));
                }
            }
        }
    }
    let shown_in = |list: Option<&&str>| {
        list.map(|l| {
            l.split(';')
                .filter(|d| !d.is_empty())
                .any(|d| desktops.contains(&d))
        })
    };
    let mut apps: Vec<StartupApp> = seen
        .into_iter()
        .filter_map(|(file, (scope, path))| {
            let text = fs::read_to_string(&path).ok()?;
            let keys = desktop_entry(&text)?;
            let disabled = keys.get("Hidden") == Some(&"true")
                || keys.get("X-GNOME-Autostart-enabled") == Some(&"false");
            let other_desktop = shown_in(keys.get("OnlyShowIn")) == Some(false)
                || shown_in(keys.get("NotShowIn")) == Some(true);
            Some(StartupApp {
                name: keys
                    .get("Name")
                    .map_or_else(|| file.trim_end_matches(".desktop").into(), |n| (*n).into()),
                command: keys.get("Exec").copied().unwrap_or("").into(),
                overrides_system: overridden.contains(&file),
                file: file.into(),
                scope,
                state: if disabled {
                    StartupState::Disabled
                } else if other_desktop {
                    StartupState::OtherDesktop
                } else {
                    StartupState::Enabled
                },
            })
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: Arc<str>,
    pub description: Arc<str>,
    /// `active`, `inactive`, `failed`, ...
    pub active: Arc<str>,
    /// `running`, `exited`, `dead`, ...
    pub sub: Arc<str>,
    /// Unit file state: `enabled`, `disabled`, `static`, ...; unavailable for units without a
    /// unit file (transient or generated).
    pub enabled: Reading<Arc<str>>,
}

/// Services on one bus, or why they cannot be listed.
pub type ServiceList = Result<Vec<Service>, Arc<str>>;

type Unit = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

async fn list(conn: &Connection) -> zbus::Result<(Vec<Unit>, Vec<(String, String)>)> {
    let call = |method: &'static str| {
        conn.call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            method,
            &(),
        )
    };
    let units = call("ListUnits").await?.body().deserialize()?;
    let files = call("ListUnitFiles").await?.body().deserialize()?;
    Ok((units, files))
}

/// Loaded services on the system bus, or the user's (`user`). Blocking: call off the UI thread.
pub fn services(scope: Scope) -> ServiceList {
    let result = zbus::block_on(async {
        let conn = match scope {
            Scope::System => Connection::system().await?,
            Scope::User => Connection::session().await?,
        };
        list(&conn).await
    });
    let (units, files) = result.map_err(|e| -> Arc<str> {
        let e = e.to_string();
        if e.contains("ServiceUnknown") || e.contains("NameHasNoOwner") {
            "systemd is not running on this bus".into()
        } else {
            format!("cannot list services: {e}").into()
        }
    })?;
    let states: HashMap<&str, &str> = files
        .iter()
        .filter_map(|(path, state)| Some((Path::new(path).file_name()?.to_str()?, state.as_str())))
        .collect();
    let mut services: Vec<Service> = units
        .into_iter()
        .filter(|u| u.0.ends_with(".service"))
        .map(|u| Service {
            enabled: states
                .get(u.0.as_str())
                .map_or(Reading::Unavailable, |s| Reading::Value((*s).into())),
            name: u.0.into(),
            description: u.1.into(),
            active: u.3.into(),
            sub: u.4.into(),
        })
        .collect();
    services.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(services)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_precedence_and_state() {
        let root =
            std::env::temp_dir().join(format!("load-scope-autostart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (user, sys1, sys2) = (root.join("user"), root.join("sys1"), root.join("sys2"));
        let w = |dir: &Path, file: &str, body: &str| {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(file), format!("[Desktop Entry]\n{body}")).unwrap();
        };
        w(&sys1, "a.desktop", "Name=Alpha\nExec=alpha --tray");
        w(&user, "a.desktop", "Name=Alpha\nExec=alpha\nHidden=true");
        w(
            &sys1,
            "b.desktop",
            "Name=Beta\nName[de]=Beta DE\nExec=beta\nOnlyShowIn=KDE;",
        );
        w(&sys2, "b.desktop", "Name=Beta later dir\nExec=beta2");
        w(
            &sys2,
            "c.desktop",
            "Exec=gamma\nNotShowIn=XFCE;\nX-GNOME-Autostart-enabled=true",
        );
        w(
            &sys2,
            "d.desktop",
            "Name=Delta\nExec=delta\nX-GNOME-Autostart-enabled=false",
        );
        fs::write(sys2.join("broken.desktop"), "no group here").unwrap();
        fs::write(sys2.join("notes.txt"), "[Desktop Entry]\nName=x").unwrap();

        let apps = startup_apps(Some(&user), &[sys1, sys2], &["GNOME"]);
        let got: Vec<(&str, &str, Scope, bool, StartupState)> = apps
            .iter()
            .map(|a| (&*a.name, &*a.command, a.scope, a.overrides_system, a.state))
            .collect();
        assert_eq!(
            got,
            [
                ("Alpha", "alpha", Scope::User, true, StartupState::Disabled),
                (
                    "Beta",
                    "beta",
                    Scope::System,
                    false,
                    StartupState::OtherDesktop
                ),
                ("c", "gamma", Scope::System, false, StartupState::Enabled),
                (
                    "Delta",
                    "delta",
                    Scope::System,
                    false,
                    StartupState::Disabled
                ),
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_directories_give_no_entries() {
        let none = Path::new("/nonexistent/load-scope");
        assert!(startup_apps(Some(none), &[none.join("x")], &[]).is_empty());
    }

    /// Live buses: lists services, or names why it cannot (no systemd, no bus on CI).
    #[test]
    fn live_services_list_or_reason() {
        for scope in [Scope::System, Scope::User] {
            let got = services(scope);
            eprintln!(
                "{scope:?}: {:?}",
                got.as_ref().map(|l| (l.len(), l.first().cloned()))
            );
            match got {
                Ok(list) => assert!(list.iter().all(|s| s.name.ends_with(".service"))),
                Err(why) => assert!(!why.is_empty()),
            }
        }
    }
}
