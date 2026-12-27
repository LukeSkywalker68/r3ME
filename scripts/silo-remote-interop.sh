#!/bin/sh
# Tries r3ME's link to a TV against Silo's own code: builds a stand-in Apple TV out of the Swift files of Silo's app and
# has `watch-tv` talk to it. macOS with the Xcode command line tools; everything stays on this machine.
#
#   scripts/silo-remote-interop.sh <a checkout of https://github.com/Silo-Server/silo-apple>
set -eu
app=${1:?usage: scripts/silo-remote-interop.sh <a checkout of silo-apple>}/iosApp/iosApp
root=$(cd "$(dirname "$0")/.." && pwd)
port=${PORT:-47990}
build=$(mktemp -d)
tv=
trap 'test -z "$tv" || { kill "$tv" 2>/dev/null; wait "$tv" 2>/dev/null || true; }; rm -rf "$build"' EXIT

cp "$root/crates/integrations/silo/interop/tv.swift" "$build/main.swift"
xcrun swiftc -swift-version 5 -O -o "$build/tv" "$build/main.swift" \
    "$app/Control/SiloControlProtocol.swift" "$app/Control/SiloControlSession.swift" "$app/Control/SiloControlReceiverPolicy.swift" \
    "$app/Networking/LAN/SiloFrame.swift" "$app/Networking/LAN/FramedJSONSession.swift"
cd "$root"
cargo build -q -p silo --example watch-tv
"$build/tv" "$port" identity-1 kids > "$build/tv.log" 2>&1 &
tv=$!
sleep 1

watch=${CARGO_TARGET_DIR:-target}/debug/examples/watch-tv
"$watch" "127.0.0.1:$port" identity-1 try | tee "$build/said"
if grep -q 'Err(' "$build/said" || ! grep -q '^Play: Ok' "$build/said"; then
    echo "Silo's code did not take everything:" >&2
    cat "$build/tv.log" >&2
    exit 1
fi
if "$watch" "127.0.0.1:$port" somebody-else try 2>/dev/null; then
    echo "a TV of another server let this in" >&2
    exit 1
fi
# A viewer on the same profile: ready at once. On another: the server is asked for the loan, and only the first time.
for profile in kids p1; do
    "$watch" "127.0.0.1:$port" identity-1 start "$profile" film-2 film-3 | tee -a "$build/started"
done
asked=$(grep -c 'asks the server' "$build/tv.log" || true)
if [ "$(grep -c '^film-[23]: plays' "$build/started")" != 4 ] || [ "$(grep -c ': taken$' "$build/tv.log")" != 4 ] || [ "$asked" != 1 ]; then
    echo "Silo's code did not start everything, or asked the server $asked times:" >&2
    cat "$build/tv.log" >&2
    exit 1
fi
echo "Silo's own code lets r3ME in, takes every command, starts titles for its own profile and for a borrowed one, and turns a stranger away"
