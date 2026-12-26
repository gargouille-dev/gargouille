#!/usr/bin/bash
# Installs the RPM given on a clean Fedora (a container, as root) that has the repository, as a
# user's does, then checks what it installed and that the app starts (docs/packaging.md).
set -euo pipefail

fail() { echo "$*" >&2; exit 1; }

[ $# -eq 1 ] || fail "one RPM expected, given $#: $*"
rpm=$1
version=$(rpm -qp --qf '%{version}' "$rpm")

dnf upgrade -y -q
dnf install -y -q dnf5-plugins
dnf config-manager addrepo --from-repofile=https://gargouille.dev/gargouille.repo
dnf install -y "$rpm"

# Before `rpm -V`, which fails on it too without saying why.
[ ! -e /etc/yum.repos.d/gargouille.repo.rpmnew ] ||
    fail "rpm/gargouille.repo is not the file gargouille.dev serves"
rpm -V gargouille
[ "$(gargouille --version)" = "gargouille $version" ] || fail "not version $version"
gargouille update --info | grep -qx "install Rpm" || fail "the app does not know it is the RPM"
if said=$(gargouille update 2>&1); then fail "the RPM updated itself"; fi
grep -qF "sudo dnf upgrade gargouille" <<< "$said" || fail "it does not say how to update: $said"

# Only now: what the app needs to start must have come with the package.
dnf install -y -q xorg-x11-server-Xvfb dbus-daemon
log=$(mktemp)
Xvfb :9 -screen 0 1440x900x24 > /dev/null 2>&1 &
sleep 2
DISPLAY=:9 dbus-run-session -- gargouille > /dev/null 2> "$log" &
app=$!
for _ in {1..60}; do
    grep -qE "window opened|panicked|ERROR" "$log" && break
    kill -0 "$app" 2> /dev/null || break
    sleep 1
done
cat "$log"
grep -q "window opened" "$log" || fail "it stopped, or opened no window within a minute"
! grep -qE "panicked|ERROR" "$log" || fail "the app failed"
echo "ok gargouille $version"
