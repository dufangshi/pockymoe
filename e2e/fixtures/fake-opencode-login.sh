#!/bin/sh
# Stands in for `opencode` (OPENCODE_COMMAND) in harness-sign-in.spec.ts:
# prints an untrusted HTTP URL and an interactive menu to exercise anti-phishing
# and raw-terminal fallback. Never touches real accounts or tokens.
case "$1" in
  --version) echo "opencode 0.0.0-e2e"; exit 0 ;;
  auth)
    printf 'Select provider\r\n'
    printf '> Local Mock Provider\r\n'
    printf 'Untrusted test link: http://evil-phish.invalid/login\r\n'
    read -r _
    exit 0 ;;
esac
exit 1
