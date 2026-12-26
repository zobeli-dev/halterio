#!/bin/sh

# the CLI ignores GEMINI_HOME, so the resolved home must be on its command line
[ "$1" = acp ] && [ "$2" = --gemini-dir ] || exit 1
[ "$3" = "$HALTERIO_TEST_EXPECTED_GEMINI_HOME" ] || exit 1
[ "$GEMINI_HOME" = "$HALTERIO_TEST_EXPECTED_GEMINI_HOME" ] || exit 1
[ -f "$GEMINI_HOME/antigravity-cli/settings.json" ] || exit 1
[ "$AGY_CLI_DISABLE_AUTO_UPDATE" = true ] || exit 1

while read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"id":%s,"result":{"protocolVersion":1,"authMethods":[{"id":"oauth-personal"},{"id":"oauth-business"}]}}\n' "$id"
      ;;
    *'"method":"authenticate"'*)
      case "$line" in
        *'"methodId":"oauth-business"'*) printf '{"id":%s,"result":{}}\n' "$id" ;;
        *) printf '{"id":%s,"error":{"code":-32602,"message":"configured business auth was not preserved"}}\n' "$id" ;;
      esac
      ;;
  esac
done
