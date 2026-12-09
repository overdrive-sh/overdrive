#!/usr/bin/env bash
# Probe: which quint / java / TLC does the metal box carry?
set -u
echo "uname: $(uname -a)"
for t in quint java node npm cargo; do echo "--- $t"; command -v $t; done
quint --version 2>&1
java -version 2>&1
ls ~/.quint ~/.cache/quint 2>&1 | head -20
find / -name 'tla2tools*.jar' 2>/dev/null | head
find ~ -maxdepth 4 -iname '*apalache*' 2>/dev/null | head
cd "$(dirname "$0")/../.."
pwd
