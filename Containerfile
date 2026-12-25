# bodnuti with every checker it drives, for hosts without them (and for
# macOS, where bitbake does not run). Build with:
#   docker build -t bodnuti -f Containerfile .

FROM docker.io/library/rust:1.100-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY assets ./assets
COPY src ./src
COPY tests ./tests
# The review rules and classes are built in (src/review.rs).
COPY plugins/bodnuti/skills/yocto-review-rules ./plugins/bodnuti/skills/yocto-review-rules
RUN cargo build --release --locked

# shellcheck ships as a static binary in its own image.
FROM docker.io/koalaman/shellcheck:v0.12.0 AS shellcheck

# So does trivy, which scans Django applications' requirements pins. Its
# database is not in the image: the watcher downloads it daily and mounts it
# read-only at /trivy. CI pins the same version in
# .github/install-scanners.sh.
#
# The 0.77.0 release binary carries golang.org/x/net 0.62.0 and Go 1.27.0,
# with CVE-2026-97044 and others, so build that release's source with Go
# 1.27.5 and x/net 0.64.0 instead. Go back to docker.io/aquasec/trivy once
# a release has the fixes (0.78.0). Without a VCS stamp the binary reports
# no pseudo-version that scanners would take for an old trivy.
FROM docker.io/library/golang:1.27.5-trixie AS trivy
ARG TRIVY_VERSION=0.77.0
ARG TRIVY_COMMIT=4443afacf0ed5869ea54462418ba06d9aaecdc0d
ENV CGO_ENABLED=0 GOTOOLCHAIN=local GOFLAGS="-trimpath -buildvcs=false"
WORKDIR /src
RUN git init -q . \
 && git fetch -q --depth 1 https://github.com/aquasecurity/trivy "$TRIVY_COMMIT" \
 && git checkout -q FETCH_HEAD \
 && go get golang.org/x/net@v0.64.0 \
 && go build -ldflags "-s -w -X github.com/aquasecurity/trivy/pkg/version/app.ver=$TRIVY_VERSION" \
      -o /usr/local/bin/trivy ./cmd/trivy

FROM docker.io/library/debian:trixie-slim
# Upgrade first: the base image is rebuilt only every few weeks, and a
# Debian security fix should reach the next build, not wait for it.
RUN apt-get update \
 && apt-get upgrade -y \
 && apt-get install -y --no-install-recommends git python3 python3-venv ca-certificates \
      cppcheck locales \
 && sed -i 's/^# *en_US.UTF-8/en_US.UTF-8/' /etc/locale.gen && locale-gen \
 && rm -rf /var/lib/apt/lists/*
# BitBake's server refuses to start without this locale (designs/PHASE4.md
# §10); the check parses a patch's recipes with it.
ENV LANG=en_US.UTF-8

# Python tools in one venv. The pins live in requirements.txt, where
# vulnerability scanners and Dependabot can read them.
COPY requirements.txt /tmp/requirements.txt
RUN python3 -m venv /opt/venv \
 && /opt/venv/bin/pip install --no-cache-dir -r /tmp/requirements.txt \
 && rm /tmp/requirements.txt

# A venv per Django application, with its dependencies as the application
# pins them, for Django's own checks (designs/PHASE2.md section 5.5).
COPY django /tmp/django
RUN for dir in /tmp/django/*/; do \
      app=$(basename "$dir"); \
      python3 -m venv "/opt/django/$app" \
      && "/opt/django/$app/bin/pip" install --no-cache-dir -r "$dir/requirements.txt" || exit 1; \
    done \
 && rm -rf /tmp/django

COPY --from=shellcheck /bin/shellcheck /usr/local/bin/shellcheck
COPY --from=trivy /usr/local/bin/trivy /usr/local/bin/trivy
COPY --from=build /src/target/release/bodnuti /usr/local/bin/bodnuti

# The check runs with no network, no secret and read-only mounts, so
# BitBake may parse a patch's recipes here (designs/PHASE4.md §10).
ENV PATH=/opt/venv/bin:$PATH \
    BODNUTI_SANDBOXED=1 \
    BODNUTI_SHELLCHECK=shellcheck \
    BODNUTI_PYTHON=/opt/venv/bin/python \
    BODNUTI_OELINT=/opt/venv/bin/oelint-adv \
    BODNUTI_B4=/opt/venv/bin/b4 \
    BODNUTI_RUFF=/opt/venv/bin/ruff \
    BODNUTI_DJLINT=/opt/venv/bin/djlint \
    BODNUTI_TRIVY=trivy \
    BODNUTI_TRIVY_DB=/trivy \
    XDG_CACHE_HOME=/tmp/.cache

# Patches are untrusted input; nothing here needs root. XDG_CACHE_HOME
# points b4's cache at /tmp, so the image also runs with --read-only and a
# tmpfs on /tmp.
RUN useradd --create-home bodnuti \
 && git config --system --add safe.directory '*'
USER bodnuti
WORKDIR /work
ENTRYPOINT ["bodnuti"]
