#!/bin/sh
# Installs pinned trivy and gitleaks release binaries into /usr/local/bin,
# checking each against its release's checksum file. Pinned here, not taken
# from a third-party action, so a CI run only ever runs these versions.
set -eu

TRIVY=0.77.0
GITLEAKS=8.30.1

# Release asset names for this runner's architecture.
case $(uname -m) in
x86_64) trivy_arch=64bit gitleaks_arch=x64 ;;
aarch64) trivy_arch=ARM64 gitleaks_arch=arm64 ;;
*) echo "install-scanners.sh: unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

fetch() { # url
	curl -fsSLO "$1"
}

fetch "https://github.com/aquasecurity/trivy/releases/download/v$TRIVY/trivy_${TRIVY}_Linux-$trivy_arch.tar.gz"
fetch "https://github.com/aquasecurity/trivy/releases/download/v$TRIVY/trivy_${TRIVY}_checksums.txt"
grep " trivy_${TRIVY}_Linux-$trivy_arch.tar.gz\$" "trivy_${TRIVY}_checksums.txt" | sha256sum -c -
tar -xzf "trivy_${TRIVY}_Linux-$trivy_arch.tar.gz" trivy

fetch "https://github.com/gitleaks/gitleaks/releases/download/v$GITLEAKS/gitleaks_${GITLEAKS}_linux_$gitleaks_arch.tar.gz"
fetch "https://github.com/gitleaks/gitleaks/releases/download/v$GITLEAKS/gitleaks_${GITLEAKS}_checksums.txt"
grep " gitleaks_${GITLEAKS}_linux_$gitleaks_arch.tar.gz\$" "gitleaks_${GITLEAKS}_checksums.txt" | sha256sum -c -
tar -xzf "gitleaks_${GITLEAKS}_linux_$gitleaks_arch.tar.gz" gitleaks

sudo install -m 755 trivy gitleaks /usr/local/bin/
trivy --version
gitleaks version
