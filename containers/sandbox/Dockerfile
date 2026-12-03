# Sandbox device image (docs/sandboxes.md). Build it with build.sh, which
# assembles the context: bin/pockymoe (a Linux x64 release executable) and
# web/ (the Web bundle of the same release).
#
# It reuses the environment image's pinned layers instead of copying its
# recipe, so the harnesses stay identical. Build that image first:
#   docker build --platform linux/amd64 -t pockymoe-environment-api:2026-11-07 containers/environment
ARG ENVIRONMENT_IMAGE=pockymoe-environment-api:2026-11-07
FROM ${ENVIRONMENT_IMAGE}

ARG POCKYMOE_VERSION
USER root
# ssh-keygen / SSH git remotes and sudo for the default `standard` sandbox
# profile (locked sandboxes disable setuid elevation via kernel
# no-new-privileges using this same image). apt remains usable in standard
# sandboxes. Versions come from the base image's signed Ubuntu snapshot.
# hadolint ignore=DL3008
RUN test -n "${POCKYMOE_VERSION}" \
    && apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        openssh-client \
        sudo \
    && rm -rf /var/lib/apt/lists/*

COPY --chown=0:0 --chmod=0555 bin/pockymoe /opt/pockymoe/bin/pockymoe
COPY --chown=0:0 web/ /opt/pockymoe/web/
# Strip setuid/setgid from every binary except /usr/bin/sudo (kept 4755).
# UID 1000 may run anything with sudo, without a password (`#1000` is a user ID
# in sudoers, not a comment). Locked sandboxes set `no-new-privileges:true` in
# Compose, so the kernel ignores sudo's setuid bit there: one image serves both
# profiles (docs/environments.md#privilege-profiles). /credentials holds the
# optional host sign-in mounts.
RUN find / -xdev -type f -perm /6000 ! -path /usr/bin/sudo -exec chmod a-s {} + \
    && chmod 4755 /usr/bin/sudo \
    && printf 'Defaults !requiretty\n#1000 ALL=(ALL:ALL) NOPASSWD: ALL\n' > /etc/sudoers.d/pockymoe \
    && chmod 0440 /etc/sudoers.d/pockymoe \
    && visudo -cf /etc/sudoers.d/pockymoe \
    && mkdir -p /credentials \
    && chmod -R a+rX,go-w /opt/pockymoe/web \
    && test -f /opt/pockymoe/web/index.html \
    && test "$(/opt/pockymoe/bin/pockymoe version)" = "${POCKYMOE_VERSION}"

# HOME (and with it the device configuration, database, identity key, harness
# logins, gh, ~/.ssh and updated releases) is the `state` volume; repositories
# are on the `work` volume. The Supervisor listens on loopback only.
# `npm install -g` goes to ~/.local, whose bin comes last on PATH so it cannot
# shadow system tools, and gh, Codex and Claude keep their configuration under
# HOME (or mounted under /credentials when optional host sign-ins are attached).
ENV POCKYMOE_WORKSPACE_ROOT=/pockymoe/workspace \
    POCKYMOE_HOST=127.0.0.1 \
    NPM_CONFIG_PREFIX=/pockymoe/state/.local \
    PATH=/opt/pockymoe/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/pockymoe/state/.local/bin

LABEL org.opencontainers.image.title="Pockymoe sandbox" \
      org.opencontainers.image.source="https://github.com/dufangshi/pockymoe" \
      org.opencontainers.image.version="${POCKYMOE_VERSION}"

# Keep UID 1000 as the default process user (Claude Code `bypassPermissions`
# refuses UID 0; agents and terminals run as UID 1000 and invoke `sudo` in
# standard sandboxes when installing system packages or editing /etc).
USER 1000:1000
WORKDIR /pockymoe/workspace
ENTRYPOINT ["/opt/pockymoe/bin/pockymoe", "container-run"]
