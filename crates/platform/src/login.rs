//! Running in the background with no window, and starting at login (#101, #102).
//!
//! | | Running with no window | Starting at login |
//! |---|---|---|
//! | Linux | the Background portal, best effort: GNOME lists Gargouille under "Background apps" | an XDG autostart entry, `~/.config/autostart` |
//! | macOS | always | a launch agent, `~/Library/LaunchAgents` |
//! | Windows | always | the user's `Run` key |
//!
//! Started at login, Gargouille is given [`LOGIN_FLAG`].

use std::path::Path;

use crate::AppIdentity;

/// What Gargouille is started with at login.
pub const LOGIN_FLAG: &str = "--login";

/// What the desktop allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    /// Gargouille may run with no window open.
    pub background: bool,
    /// Gargouille starts at login.
    pub at_login: bool,
}

/// Asks the desktop to let Gargouille run with no window, and to start it at login or not.
///
/// # Errors
///
/// When the desktop cannot be asked, or the login item cannot be written or removed.
pub async fn run_in_background(app: &AppIdentity, at_login: bool, reason: &str) -> Result<Grant, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    platform::run_in_background(app, at_login, reason, &exe).await
}

/// `path` as one argument of a desktop entry's `Exec`, in two passes as the Desktop Entry
/// specification reads it back: `Exec`'s quoting (in double quotes, a backslash before `"`,
/// `` ` ``, `$` and `\`; `%` doubled), then a string value's escaping (each backslash doubled).
#[cfg_attr(
    all(not(test), not(target_os = "linux")),
    expect(dead_code, reason = "Linux only; tested everywhere")
)]
fn exec_argument(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('"');
    for character in path.chars() {
        if matches!(character, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    // `%` is a field code: a literal one is doubled.
    let quoted = quoted.replace('%', "%%");
    // The key's value is a string, whose backslashes are escapes themselves.
    quoted.replace('\\', "\\\\")
}

/// The XDG autostart entry that starts `exe` at login.
#[cfg_attr(
    all(not(test), not(target_os = "linux")),
    expect(dead_code, reason = "Linux only; tested everywhere")
)]
fn desktop_entry(app: &AppIdentity, exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={exec} {LOGIN_FLAG}\nIcon={id}\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        name = app.name,
        exec = exec_argument(&exe.display().to_string()),
        id = app.id,
    )
}

/// `text` safe inside a property list's string.
#[cfg_attr(
    all(not(test), not(target_os = "macos")),
    expect(dead_code, reason = "macOS only; tested everywhere")
)]
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The launch agent that starts `exe` at login.
#[cfg_attr(
    all(not(test), not(target_os = "macos")),
    expect(dead_code, reason = "macOS only; tested everywhere")
)]
fn launch_agent(app: &AppIdentity, exe: &Path) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{id}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{exe}</string>\n\t\t<string>{LOGIN_FLAG}</string>\n\t</array>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         </dict>\n</plist>\n",
        id = xml_text(app.id),
        exe = xml_text(&exe.display().to_string()),
    )
}

/// The `Run` key's value that starts `exe` at login.
#[cfg_attr(
    all(not(test), not(windows)),
    expect(dead_code, reason = "Windows only; tested everywhere")
)]
fn run_value(exe: &Path) -> String {
    format!("\"{}\" {LOGIN_FLAG}", exe.display())
}

/// Writes `text` at `path` when `on`, or removes it; nothing there and nothing wanted is fine.
#[cfg_attr(all(not(test), windows), expect(dead_code, reason = "Linux and macOS"))]
fn write_or_remove(path: &Path, text: &str, on: bool) -> Result<(), String> {
    if on {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }
}

/// The user's home, or an error saying it is not known.
#[cfg(target_os = "macos")]
fn home() -> Result<std::path::PathBuf, String> {
    etcetera::home_dir().map_err(|_| "cannot find the home directory".to_owned())
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::Path;

    use ashpd::desktop::background::Background;

    use super::{Grant, desktop_entry, write_or_remove};
    use crate::AppIdentity;
    use etcetera::BaseStrategy as _;

    pub(super) async fn run_in_background(
        app: &AppIdentity,
        at_login: bool,
        reason: &str,
        exe: &Path,
    ) -> Result<Grant, String> {
        // The portal knows the app by its id once registered (xdg-desktop-portal 1.19); an older
        // one, or none, lets the app run anyway.
        if let Ok(id) = ashpd::AppID::try_from(app.id) {
            let _ = ashpd::register_host_app(id).await;
        }
        let background = ask(reason).await.unwrap_or(true);
        let config = etcetera::choose_base_strategy()
            .map_err(|_| "cannot find the home directory".to_owned())?
            .config_dir();
        let entry = config.join("autostart").join(format!("{}.desktop", app.id));
        write_or_remove(&entry, &desktop_entry(app, exe), at_login)?;
        Ok(Grant { background, at_login })
    }

    /// Asks the Background portal whether the app may run with no window. Starting at login is the
    /// autostart entry's, not the portal's.
    async fn ask(reason: &str) -> Result<bool, ashpd::Error> {
        let request = Background::request()
            .reason(reason)
            .auto_start(false)
            .dbus_activatable(false)
            .send()
            .await?;
        match request.response() {
            Ok(answer) => Ok(answer.run_in_background()),
            Err(ashpd::Error::Response(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::future::{Ready, ready};
    use std::path::Path;

    use super::{Grant, home, launch_agent, write_or_remove};
    use crate::AppIdentity;

    /// Nothing to ask: the launch agent is written at once, so the future is ready.
    pub(super) fn run_in_background(
        app: &AppIdentity,
        at_login: bool,
        _: &str,
        exe: &Path,
    ) -> Ready<Result<Grant, String>> {
        ready(write_launch_agent(app, at_login, exe))
    }

    fn write_launch_agent(app: &AppIdentity, at_login: bool, exe: &Path) -> Result<Grant, String> {
        let agent = home()?
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", app.id));
        write_or_remove(&agent, &launch_agent(app, exe), at_login)?;
        Ok(Grant {
            background: true,
            at_login,
        })
    }
}

#[cfg(windows)]
mod platform {
    use std::future::{Ready, ready};
    use std::path::Path;

    use super::{Grant, run_value};
    use crate::AppIdentity;

    /// The user's programs started at login.
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    /// Nothing to ask: the Run value is written at once, so the future is ready.
    pub(super) fn run_in_background(
        app: &AppIdentity,
        at_login: bool,
        _: &str,
        exe: &Path,
    ) -> Ready<Result<Grant, String>> {
        ready(write_run_value(app, at_login, exe))
    }

    fn write_run_value(app: &AppIdentity, at_login: bool, exe: &Path) -> Result<Grant, String> {
        let key = windows_registry::CURRENT_USER
            .create(RUN)
            .map_err(|error| error.to_string())?;
        if at_login {
            key.set_string(app.name, run_value(exe))
                .map_err(|error| error.to_string())?;
        } else if key.get_string(app.name).is_ok() {
            key.remove_value(app.name).map_err(|error| error.to_string())?;
        }
        Ok(Grant {
            background: true,
            at_login,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: AppIdentity = AppIdentity::GARGOUILLE;

    #[test]
    fn the_autostart_entry_runs_the_binary_at_login_quoted() {
        let entry = desktop_entry(&APP, Path::new("/opt/My Apps/gargouille"));
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\n"), "{entry}");
        assert!(
            entry.contains("\nExec=\"/opt/My Apps/gargouille\" --login\n"),
            "{entry}"
        );
        assert!(entry.contains("\nIcon=dev.gargouille.Gargouille\n"), "{entry}");
        // Exec's quoting (a backslash before `"`, `` ` ``, `$` and `\`), then the string value's
        // escaping (each backslash doubled): what GLib reads back is the path.
        assert_eq!(
            exec_argument(r#"/opt/My Apps/a"b$c`d\e%f"#),
            r#""/opt/My Apps/a\\"b\\$c\\`d\\\\e%%f""#
        );
        assert_eq!(exec_argument("/usr/bin/gargouille"), "\"/usr/bin/gargouille\"");
    }

    #[test]
    fn the_launch_agent_runs_the_binary_at_load() {
        let agent = launch_agent(
            &APP,
            Path::new("/Applications/Gargouille.app/Contents/MacOS/gargouille"),
        );
        assert!(agent.contains("<string>dev.gargouille.Gargouille</string>"), "{agent}");
        assert!(
            agent.contains(
                "<string>/Applications/Gargouille.app/Contents/MacOS/gargouille</string>\n\t\t<string>--login</string>"
            ),
            "{agent}"
        );
        assert!(agent.contains("<key>RunAtLoad</key>\n\t<true/>"), "{agent}");
        assert!(launch_agent(&APP, Path::new("/a&b")).contains("<string>/a&amp;b</string>"));
    }

    #[test]
    fn the_run_value_quotes_the_binary() {
        assert_eq!(
            run_value(Path::new(r"C:\Users\me\AppData\Local\Gargouille\gargouille.exe")),
            r#""C:\Users\me\AppData\Local\Gargouille\gargouille.exe" --login"#
        );
    }

    #[test]
    fn a_login_item_is_written_then_removed_and_removing_none_is_fine() {
        let dir = std::env::temp_dir().join(format!("gargouille-login-{}", std::process::id()));
        let path = dir.join("autostart").join("app.desktop");
        write_or_remove(&path, "entry", true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "entry");
        write_or_remove(&path, "entry", false).unwrap();
        assert!(!path.exists());
        write_or_remove(&path, "entry", false).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
