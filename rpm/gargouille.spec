# The RPM (docs/packaging.md). `.copr/srpm.sh` makes the source package: it fills in the version
# and the release from Cargo.toml and git, and bundles every crate, so the build needs no network.
# The compiler is Fedora's own Rust, which must not be older than rust-version in Cargo.toml.

%global app_id dev.gargouille.Gargouille
# No debuginfo package: the release profile has no debug information. The binary keeps its symbols,
# which name the functions in a crash's backtrace.
%global debug_package %{nil}
# The files' dates come from the build: there is no %%changelog here, CHANGELOG.md has the changes.
%global source_date_epoch_from_changelog 0

Name:           gargouille
# Both are placeholders, which .copr/srpm.sh replaces.
Version:        0
Release:        0%{?dist}
Summary:        A workbench for notifications from GitHub, GitLab and Jira

License:        GPL-3.0-or-later
URL:            https://github.com/gargouille-dev/gargouille
Source0:        %{name}-%{version}.tar.gz
# Every crate of Cargo.lock, and the Cargo configuration that reads them.
Source1:        %{name}-%{version}-vendor.tar.zst

ExclusiveArch:  x86_64

BuildRequires:  cargo >= 1.100
BuildRequires:  rust >= 1.100
BuildRequires:  clang
BuildRequires:  gcc
BuildRequires:  zstd
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
BuildRequires:  fontconfig-devel
BuildRequires:  freetype-devel
BuildRequires:  libxcb-devel
BuildRequires:  libxkbcommon-x11-devel
BuildRequires:  libzstd-devel
BuildRequires:  wayland-devel

# Opened while it runs, so RPM can't find them in the binary.
Requires:       libwayland-client.so.0()(64bit)
Requires:       libvulkan.so.1()(64bit)
Requires:       hicolor-icon-theme
# GPUI stops at start when the system has none of the fonts it falls back to: this brings Noto Sans.
Requires:       default-fonts-core-sans
# A Vulkan driver, and git for sessions that work in a repository.
Recommends:     mesa-vulkan-drivers%{?_isa}
Recommends:     git-core

%description
Gargouille gathers what needs you on GitHub, GitLab and Jira, and lets you
work on it with coding agents.

%prep
%autosetup -a 1

%build
export CARGO_HOME="$PWD/.cargo-home"
cargo build --release --locked --offline --package gargouille --no-default-features %{?_smp_mflags}

%install
install -Dpm755 target/release/gargouille %{buildroot}%{_bindir}/gargouille
install -Dpm644 linux/%{app_id}.metainfo.xml %{buildroot}%{_metainfodir}/%{app_id}.metainfo.xml
install -Dpm644 assets/icon/%{app_id}.png %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/%{app_id}.png
install -Dpm644 rpm/gargouille.repo %{buildroot}%{_sysconfdir}/yum.repos.d/gargouille.repo
desktop-file-install --dir=%{buildroot}%{_datadir}/applications linux/%{app_id}.desktop

%check
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/%{app_id}.metainfo.xml
test "$(%{buildroot}%{_bindir}/gargouille --version)" = "gargouille %{version}"
# dnf updates it: built with the updater, it would replace its own files.
%{buildroot}%{_bindir}/gargouille update --info | grep -qx "updater off"

%files
%license LICENSE NOTICE
%{_bindir}/gargouille
# The file the user added the repository with: an update can then change it, unless they edited it.
%config(noreplace) %{_sysconfdir}/yum.repos.d/gargouille.repo
%{_datadir}/applications/%{app_id}.desktop
%{_datadir}/icons/hicolor/512x512/apps/%{app_id}.png
%{_metainfodir}/%{app_id}.metainfo.xml
