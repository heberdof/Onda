#!/bin/sh
# conferir-licencas.sh [LIST]: the licence of every library of Onda is in the list of the accepted ones (a
# configuration of cargo-deny; without it, the deny.toml of the folder above Onda's). Uses no network.
# Exits with 3 when it could not check, and with cargo-deny's own error when a licence is refused.
set -eu
onda=$(cd "$(dirname "$0")/.." && pwd)
list=${1:-$onda/../deny.toml}
command -v cargo-deny > /dev/null || { echo "conferir-licencas: cargo-deny is not installed; nothing was checked" >&2; exit 3; }
[ -f "$list" ] || { echo "conferir-licencas: no list of licences in $list; nothing was checked" >&2; exit 3; }
exec cargo-deny --offline --locked --manifest-path "$onda/Cargo.toml" --config "$list" check --hide-inclusion-graph licenses
