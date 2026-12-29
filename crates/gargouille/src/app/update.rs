//! `gargouille update`: the updater from the command line (docs/updates.md).

use anyhow::{Result, bail};
use gargouille_platform::Install;
use gargouille_update::Channel;

/// Prints the update channel (`--info`), or checks for a newer release and, with `yes`,
/// installs it.
///
/// # Errors
///
/// When this installation does not update itself, or when the check or the installation fails.
pub fn run(yes: bool, info: bool) -> Result<()> {
    let channel = Channel::current();
    let install = Install::detect();
    if info {
        println!("key {}", channel.key_id()?);
        println!("endpoint {}", channel.endpoint);
        println!("install {install:?}");
        println!("updater {}", if cfg!(feature = "self-update") { "on" } else { "off" });
        #[cfg(feature = "self-update")]
        if let Some(blocked) = crate::config::setup::blocked() {
            println!("blocked {blocked:?}");
        }
        return Ok(());
    }
    if let Some(command) = install.update_command() {
        bail!("the package manager updates this installation: {command}");
    }
    if !cfg!(feature = "self-update") {
        bail!("this build has no updater");
    }
    if !install.updates_itself() {
        bail!("this installation ({install:?}) does not update itself");
    }
    check_and_install(channel, yes)
}

#[cfg(feature = "self-update")]
fn check_and_install(channel: Channel, yes: bool) -> Result<()> {
    use gargouille_update::{Blocked, PackagerUpdater, Updater as _};

    let current = env!("CARGO_PKG_VERSION");
    let updater = PackagerUpdater::new(current, channel)?;
    let Some(release) = updater.check()? else {
        println!("up to date ({current})");
        return Ok(());
    };
    println!("update available: {} (running {current})", release.version);
    if yes {
        match crate::config::setup::blocked() {
            Some(Blocked::ReadOnly) => bail!(
                "this copy runs from a read-only place, such as its disk image: move it to Applications and open it from there"
            ),
            Some(Blocked::NotAllowed) => bail!(
                "this account may not replace this copy: whoever installed it can update it, or move your own copy to ~/Applications"
            ),
            None => {}
        }
        let package = updater.download(&release, &|_| {})?;
        // Nothing started after it: on Windows the installer runs unseen, as macOS replaces the
        // app, and the user opens it when they want.
        updater.install(package, false)?;
        println!("installed {}", release.version);
    }
    Ok(())
}

#[cfg(not(feature = "self-update"))]
fn check_and_install(_channel: Channel, _yes: bool) -> Result<()> {
    unreachable!("checked by run")
}
