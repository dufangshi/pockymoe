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
# ssh-keygen and SSH git remotes. Versions come from the environment image's
# signed Ubuntu snapshot.
# hadolint ignore=DL3008
RUN test -n "${POCKYMOE_VERSION}" \
    && apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-client \
    && rm -rf /var/lib/apt/lists/*

COPY --chown=0:0 --chmod=0555 bin/pockymoe /opt/pockymoe/bin/pockymoe
COPY --chown=0:0 web/ /opt/pockymoe/web/
# No setuid or setgid programs: nothing in a sandbox runs with more than the
# sandbox user's rights (no-new-privileges also blocks them at runtime).
RUN find / -xdev -type f -perm /6000 -exec chmod a-s {} + \
    && chmod -R a+rX,go-w /opt/pockymoe/web \
    && test -f /opt/pockymoe/web/index.html \
    && test "$(/opt/pockymoe/bin/pockymoe version)" = "${POCKYMOE_VERSION}"

# HOME (and with it the device configuration, database, identity key, harness
# logins, gh, ~/.ssh and updated releases) is the `state` volume; repositories
# are on the `work` volume. The Supervisor listens on loopback only.
# The root is read-only: `npm install -g` goes to ~/.local, whose bin comes
# last on PATH so it cannot shadow system tools, and
# gh, Codex and Claude keep their configuration under HOME (environment image).
ENV POCKYMOE_WORKSPACE_ROOT=/pockymoe/workspace \
    POCKYMOE_HOST=127.0.0.1 \
    NPM_CONFIG_PREFIX=/pockymoe/state/.local \
    PATH=/opt/pockymoe/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/pockymoe/state/.local/bin

LABEL org.opencontainers.image.title="Pockymoe sandbox" \
      org.opencontainers.image.source="https://github.com/dufangshi/pockymoe" \
      org.opencontainers.image.version="${POCKYMOE_VERSION}"

# Run with an init (compose `init: true`), user 1000, a read-only root,
# a writable tmpfs /tmp, and named volumes on /pockymoe/state and
# /pockymoe/workspace.
USER 1000:1000
WORKDIR /pockymoe/workspace
ENTRYPOINT ["/opt/pockymoe/bin/pockymoe", "container-run"]
