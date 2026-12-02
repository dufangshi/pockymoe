#!/bin/sh
# Stands in for `codex` (CODEX_COMMAND) in harness-sign-in.spec.ts: Settings
# lists it as installed, and its sign-in, `codex login --device-auth`, runs in
# the real PTY of a sign-in window. It never touches real accounts or tokens.
case "$1" in
  --version) echo "codex-cli 0.0.0-e2e"; exit 0 ;;
  login)
    printf 'Welcome to Codex [v0.0.0-e2e]\r\n'
    printf 'Fake device login (%s)\r\n\r\n' "$2"
    printf '1. Open this link in your browser and sign in to your account\r\n'
    printf '   https://auth.openai.com/codex/device\r\n\r\n'
    printf '2. Enter this one-time code (expires in 15 minutes)\r\n'
    printf '   EG5M-8MQVY\r\n\r\n'
    read -r answer
    printf '\r\nSigned in as %s\r\n' "${answer:-fake-user}"
    exit 0 ;;
esac
exit 1
