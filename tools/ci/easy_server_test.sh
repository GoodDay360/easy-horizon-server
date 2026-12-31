#!/usr/bin/env bash
# The bash -c checks below get their values as arguments, so their single quotes are meant.
# shellcheck disable=SC2016
# easy-horizon: tests for ./easy-server, on any machine with bash, curl, tar and sha256sum (Git Bash on
# Windows too). It runs the real script against a release mirror made here, in a scratch folder: tags
# in a file (EASY_HORIZON_RELEASES), releases as file:// folders (EASY_HORIZON_DOWNLOAD), and stub
# programs in the bundles that log what they are asked to do. Nothing is downloaded from the internet.
#
#   tools/ci/easy_server_test.sh
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
script=$root/easy-server
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mirror=$work/mirror
fails=0

# ---------------------------------------------------------------- the mirror

# release TAG MC: a release folder with a bundle of stubs built "for" MC, a facts archive and SHA256SUMS.
release() {
    local tag=$1 mc=$2 d=$mirror/$1 b=$work/bundle-$1
    mkdir -p "$d" "$b"
    cat >"$b/horizon-server" <<EOF
#!/usr/bin/env bash
# Stub horizon-server from $tag (Minecraft $mc).
echo "horizon-server $tag \$*" >>"\$EASY_TEST_LOG"
case "\$1" in
    init) printf 'port = 25565\n' >server.toml ;;
    import-resources) rm -rf resources && cp -r "\$2" resources ;;
    status) if [ -f running ]; then echo '{"phase":"running"}'; else echo '{"phase":"stopped"}'; fi ;;
    backup) mkdir -p backups && : >"backups/20270101-000000-\$2.zip" ;;
    run | start) echo "running $tag" ;;
esac
EOF
    cat >"$b/horizon-prepare" <<EOF
#!/usr/bin/env bash
echo "horizon-prepare $tag \$*" >>"\$EASY_TEST_LOG"
while [ \$# -gt 0 ]; do case "\$1" in --output) out=\$2; shift 2 ;; *) shift ;; esac; done
mkdir -p "\$out" && printf '{"minecraft":"$mc","release":"$tag"}\n' >"\$out/horizon-resources.json"
EOF
    cat >"$b/easy-horizon-files" <<EOF
#!/usr/bin/env bash
echo "easy-horizon-files $tag \$*" >>"\$EASY_TEST_LOG"
mkdir -p "\$3/versions/$mc" "\$3/assets/indexes"
: >"\$3/versions/$mc/$mc.jar"; : >"\$3/assets/indexes/x.json"
EOF
    printf '#!/bin/sh\n' >"$b/horizon-engine"
    : >"$b/horizon-wasm-std.wasm"
    chmod +x "$b"/*
    (cd "$b" && tar -czf "$d/easy-horizon-server-linux-armv7.tar.gz" ./*)
    printf 'facts for %s\n' "$tag" >"$d/horizon-facts-$mc.zip"
    (cd "$d" && sha256sum easy-horizon-server-linux-armv7.tar.gz "horizon-facts-$mc.zip" >SHA256SUMS)
}

release server@1.0.0 26.4.1
release server@1.0.2 26.4.1
release server@26.4.1-p1 26.4.1
release server@26.4.1-p2 26.4.1
release server@27.0.0-p1 27.0.0
release server@26.10-p1 26.10
tags=$work/tags
# The draft of a version that isn't published is simply not in the list.
publish() { printf '%s\n' "$@" >"$tags"; }

# A file:// URL curl understands, on Windows too.
url=$mirror
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) url=$(cygpath -m "$mirror") ;; esac
export EASY_HORIZON_RELEASES=$tags EASY_HORIZON_DOWNLOAD=file://$url EASY_SERVER_PLATFORM=linux-armv7
export EASY_TEST_LOG=$work/log
unset HORIZON_SERVER_HOME HORIZON_EULA

# ---------------------------------------------------------------- helpers

# A copy of the script in a folder of its own (its data goes beside it), like a user's download.
place() { mkdir -p "$1" && cp "$script" "$1/easy-server" && chmod +x "$1/easy-server"; }
run() { : >"$EASY_TEST_LOG"; out=$("$here/easy-server" "$@" 2>&1) && status=0 || status=$?; }
ok() { printf 'ok    %s\n' "$1"; }
bad() { printf 'FAIL  %s\n%s\n' "$1" "$out" | sed 's/^/      /;1s/^      //' ; fails=$((fails + 1)); }
expect() { # expect DESCRIPTION CONDITION...
    local what=$1; shift
    if "$@"; then ok "$what"; else bad "$what"; fi
}
has() { grep -qF -- "$1" <<<"$out"; }
logged() { grep -qF -- "$1" "$EASY_TEST_LOG"; }
filed() { [ "$(tr -d '\r\n' <"$1" 2>/dev/null)" = "$2" ]; }
data() { printf '%s' "$here/easy-server-data"; }
srv() { printf '%s' "$(data)/servers/My server"; }

# ---------------------------------------------------------------- the walkthrough

publish server@1.0.0 server@1.0.2 server@26.4.1-p1 server@27.0.0-p1 server@26.10-p1

here=$work/a; place "$here"
run setup
expect "setup without the EULA stops before downloading" [ "$status" != 0 ]
expect "  and downloads nothing" [ ! -d "$(data)/bin" ]

run setup --accept-eula
expect "setup with no --version takes the newest version (27.0.0)" filed "$(data)/minecraft-version" 27.0.0
expect "  from its newest release" filed "$(data)/release" server@27.0.0-p1
expect "  and makes the game files from it" grep -q '"release":"server@27.0.0-p1"' "$(srv)/resources/horizon-resources.json"
expect "  then writes server.toml" logged "horizon-server server@27.0.0-p1 init --eula"

here=$work/b; place "$here"
run setup --version=26.4.1 --accept-eula
expect "setup --version=26.4.1 takes 26.4.1's newest patch" filed "$(data)/release" server@26.4.1-p1
expect "  and its facts archive" [ -f "$(data)/cache/facts/server@26.4.1-p1/horizon-facts-26.4.1.zip" ]
expect "  and Mojang's 26.4.1 jar" logged "--client-jar $(data)/cache/minecraft/versions/26.4.1/26.4.1.jar"

run start --port 25570
expect "start uses the remembered version and downloads nothing" [ "$status" = 0 ]
expect "  (no download)" bash -c '! grep -q "Downloading" <<<"$1"' _ "$out"
expect "  runs the server" has "running server@26.4.1-p1"
expect "  and sets the port" grep -q '^port = 25570$' "$(srv)/server.toml"

run start --version 27.0.0
expect "start --version with another version refuses and names update" has "update --version 27.0.0"

run update
expect "update with nothing newer says so" has "already installed"

publish server@1.0.0 server@1.0.2 server@26.4.1-p1 server@26.4.1-p2 server@27.0.0-p1 server@26.10-p1
run update
expect "update takes the new patch of the same version" filed "$(data)/release" server@26.4.1-p2
expect "  keeps the version" filed "$(data)/minecraft-version" 26.4.1
expect "  remakes the game files" filed "$(srv)/easy-server-release" server@26.4.1-p2
expect "  and makes no backup" [ ! -d "$(srv)/backups" ]

: >"$(srv)/running"
run update --version 27.0.0
expect "update refuses while the server runs" bash -c '[ "$1" != 0 ] && grep -q "is running" <<<"$2"' _ "$status" "$out"
rm -f "$(srv)/running"

run update --version 26.10
expect "update to 26.10 from 26.4.1 (26.10 is newer)" filed "$(data)/minecraft-version" 26.10
expect "  backs the world up first" [ -f "$(srv)/backups/20270101-000000-before-26-10.zip" ]

run update --version 27.0.0
expect "update --version 27.0.0 moves the server" filed "$(data)/minecraft-version" 27.0.0
expect "  with the new game files" grep -q '"minecraft":"27.0.0"' "$(srv)/resources/horizon-resources.json"

run update --version 26.4.1
expect "update to an older version refuses" bash -c '[ "$1" != 0 ] && grep -q "older version" <<<"$2"' _ "$status" "$out"
expect "  and changes nothing" filed "$(data)/minecraft-version" 27.0.0

run update --version 9.9.9
expect "an unknown version is refused, naming the ones there are" has "Releases exist for: 26.4.1 26.10 27.0.0"

run versions
expect "versions lists every version, newest first, and this server's" bash -c 'head -1 <<<"$1" | grep -q "^27.0.0 .*server@27.0.0-p1.*this server"' _ "$out"

run stop
expect "stop goes to horizon-server" logged "horizon-server server@27.0.0-p1 stop"

# A folder made by ./horizon-server before the rename: horizon-server-data with programs from server@1.0.2
# and no record of the version or the release.
here=$work/old; mkdir -p "$here"
old=$here/horizon-server-data
mkdir -p "$old/bin" "$old/servers/My server/resources"
tar -xzf "$mirror/server@1.0.2/easy-horizon-server-linux-armv7.tar.gz" -C "$old/bin"
printf 'port = 25565\n' >"$old/servers/My server/server.toml"
printf '{"minecraft":"26.4.1"}\n' >"$old/servers/My server/resources/horizon-resources.json"
cp "$script" "$here/easy-server"; chmod +x "$here/easy-server"
run start
expect "an old horizon-server-data folder is used and starts with no download" bash -c 'grep -q "running server@1.0.2" <<<"$1" && ! grep -q Downloading <<<"$1"' _ "$out"
expect "  as Minecraft 26.4.1" has "Minecraft 26.4.1"
run update
expect "update on it takes 26.4.1's newest patch" filed "$old/release" server@26.4.1-p2
expect "  and no backup (same version)" [ ! -d "$old/servers/My server/backups" ]

# Only old-scheme releases published (a script run against the releases of before).
publish server@1.0.0 server@1.0.2
here=$work/c; place "$here"
run setup --accept-eula
expect "with only server@1.0.x published, setup takes server@1.0.2 as 26.4.1" filed "$(data)/release" server@1.0.2

echo
if [ "$fails" = 0 ]; then echo "All easy-server tests pass."; else echo "$fails easy-server test(s) failed."; exit 1; fi
