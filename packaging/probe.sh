#!/usr/bin/env bash
# Spielt die Linux-Pakete in frischen Containern ein, startet die App ohne
# Bildschirm und entfernt sie wieder. Aufruf: probe.sh Ordner
set -euo pipefail
dir=$(cd "$1" && pwd)
run=$(command -v docker || command -v podman)
# Ohne Bildschirm endet die App mit einer Meldung, aber sie muss laden.
check='desktop=/usr/share/applications/wyrmlink.desktop
test -x /usr/bin/wyrmlink && grep -q "^Exec=wyrmlink$" $desktop
! ldd /usr/bin/wyrmlink* | grep "not found"
out=$(wyrmlink 2>&1 || true); ! echo "$out" | grep -E "error while loading|GLIBC"'
"$run" run --rm -v "$dir:/p:ro,z" docker.io/library/ubuntu:24.04 bash -ec "
    apt-get -qq update; apt-get -qq install -y --no-install-recommends /p/WyrmLink-Linux.deb > /dev/null
    $check
    apt-get -qq remove -y wyrmlink > /dev/null; test ! -e /usr/bin/wyrmlink; echo DEB ok"
"$run" run --rm -v "$dir:/p:ro,z" docker.io/library/fedora:latest bash -ec "
    dnf -q install -y /p/WyrmLink-Linux.rpm > /dev/null
    $check
    dnf -q remove -y wyrmlink > /dev/null; test ! -e /usr/bin/wyrmlink; echo RPM ok"
