#!/bin/sh
# Stands in for `claude` (CLAUDE_COMMAND) in harness-sign-in.spec.ts: prints a
# wrapped Claude OAuth URL and waits for a pasted code on stdin. Never touches
# real accounts or tokens.
case "$1" in
  --version) echo "2.0.0-e2e (Claude Code)"; exit 0 ;;
  auth)
    printf "Browser didn't open? Use the URL below to sign in\r\n\r\n"
    printf 'https://claude.ai/oauth/authorize?code=true&client_id=00000000-e2e-fake&\r\n'
    printf 'response_type=code&redirect_uri=https%%3A%%2F%%2Fconsole.anthropic.com%%2F\r\n'
    printf 'oauth%%2Fcode%%2Fcallback&state=fake-state-e2e\r\n\r\n'
    printf 'Paste code here if prompted > '
    read -r code
    printf '\r\nReceived authorization code: %s\r\n' "$code"
    exit 0 ;;
esac
exit 1
