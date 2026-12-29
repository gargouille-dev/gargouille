//! The real updater: cargo-packager's, which verifies the minisign signature of each package and
//! that the signed version is the advertised one.

use std::cell::Cell;
use std::time::Duration;

use anyhow::{Context as _, Result};
use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
use cargo_packager_updater::{Config, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode};

use crate::{Channel, Package, Release, Updater};

/// How long the update server may take to say what is new.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a download may take, on a slow line.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(30);

/// cargo-packager's updater on a [`Channel`].
#[derive(Debug)]
pub struct PackagerUpdater {
    current_version: Version,
    config: Config,
}

impl PackagerUpdater {
    /// An updater for an app at `current_version` (its `CARGO_PKG_VERSION`), on `channel`.
    ///
    /// # Errors
    ///
    /// When the version or the endpoint cannot be parsed.
    pub fn new(current_version: &str, channel: Channel) -> Result<Self> {
        Ok(Self {
            current_version: current_version.parse().context("the app version")?,
            config: Config {
                endpoints: vec![Url::parse(channel.endpoint).context("the update endpoint")?],
                pubkey: channel.public_key.trim().to_owned(),
                ..Config::default()
            },
        })
    }
}

impl Updater for PackagerUpdater {
    fn check(&self) -> Result<Option<Release>> {
        let updater = UpdaterBuilder::new(self.current_version.clone(), self.config.clone())
            .timeout(CHECK_TIMEOUT)
            .build()?;
        Ok(updater.check()?.map(|mut update| {
            // The check's own limit otherwise.
            update.timeout = Some(DOWNLOAD_TIMEOUT);
            let version = update.version.clone();
            let notes = update.body.clone();
            Release::new(version, notes, std::sync::Arc::new(update))
        }))
    }

    fn download(&self, release: &Release, progress: &dyn Fn(u8)) -> Result<Package> {
        let (received, told) = (Cell::new(0_u64), Cell::new(None));
        let bytes = found(release)?.download_extended(
            |chunk, total| {
                received.set(received.get() + chunk as u64);
                let percent = total.and_then(|total| percent(received.get(), total));
                if percent != told.get()
                    && let Some(percent) = percent
                {
                    told.set(Some(percent));
                    progress(percent);
                }
            },
            || {},
        )?;
        Ok(Package::new(release.clone(), bytes))
    }

    fn install(&self, package: Package, start_again: bool) -> Result<()> {
        let (release, bytes) = package.into_parts();
        let mut update = found(&release)?.clone();
        if !start_again {
            update.config.windows = Some(unseen());
        }
        update.install(bytes)?;
        Ok(())
    }

    fn replaces_running_app(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

/// The Windows installer run unseen, nothing started after it. Not `Quiet`: cargo-packager has it
/// start the app (`/R`). Its other mode without arguments of its own is `BasicUi`.
fn unseen() -> WindowsConfig {
    WindowsConfig {
        installer_args: Some(vec!["/S".to_owned()]),
        install_mode: Some(WindowsUpdateInstallMode::BasicUi),
    }
}

/// What cargo-packager needs to install `release`.
fn found(release: &Release) -> Result<&Update> {
    release
        .handle::<Update>()
        .context("the release was not found by this updater")
}

/// `received` of `total`, in percent; none of nothing.
fn percent(received: u64, total: u64) -> Option<u8> {
    let percent = received.saturating_mul(100).checked_div(total)?;
    Some(u8::try_from(percent.min(100)).unwrap_or(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unseen_the_installer_starts_nothing() {
        let config = unseen();
        let mode = config.install_mode.unwrap();
        let mut arguments: Vec<&str> = mode.nsis_args().to_vec();
        let ours = config.installer_args.unwrap();
        arguments.extend(ours.iter().map(String::as_str));
        assert_eq!(arguments, ["/S"], "silent, and no /R");
        let shown = WindowsUpdateInstallMode::default();
        assert_eq!(shown.nsis_args(), ["/P", "/R"], "its progress, then the app again");
    }

    #[test]
    fn progress_is_a_percentage() {
        assert_eq!(percent(0, 400), Some(0));
        assert_eq!(percent(199, 400), Some(49));
        assert_eq!(percent(400, 400), Some(100));
        assert_eq!(percent(500, 400), Some(100), "more than said");
        assert_eq!(percent(10, 0), None);
    }

    #[test]
    fn plain_http_is_never_allowed() {
        // clippy bans the builder method; this covers the `Config` field, set only here.
        let updater = PackagerUpdater::new("0.0.1", Channel::RELEASE).unwrap();
        assert!(!updater.config.dangerous_insecure_transport_protocol);
        assert_eq!(updater.config.endpoints[0].scheme(), "https");
    }

    #[test]
    fn the_key_is_passed_as_the_key_file() {
        let updater = PackagerUpdater::new("0.0.1", Channel::RELEASE).unwrap();
        assert_eq!(updater.config.pubkey, Channel::RELEASE.public_key.trim());
    }
}
