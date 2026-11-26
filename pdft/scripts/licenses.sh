#!/usr/bin/env bash
# Regenerates THIRD_PARTY_LICENSES.txt: bundled PDFium + Rust crates (cargo-about).
# The file is embedded in the exe (Settings > Open-source licenses) and shipped in the release zip.
set -euo pipefail
cd "$(dirname "$0")/.."
out=THIRD_PARTY_LICENSES.txt
{
    echo "PDF Text Export - third-party licenses"
    echo
    echo "################################################################################"
    echo "PDFium (pdfium-binaries chromium/8125), embedded in the executable"
    echo "################################################################################"
    for f in vendor/PDFIUM_LICENSE vendor/licenses/*; do
        echo
        echo "==== $(basename "$f") ===="
        echo
        # Upstream freetype.txt is Latin-1; the output must be UTF-8 for include_str!
        if iconv -f UTF-8 -t UTF-8 "$f" >/dev/null 2>&1; then cat "$f"; else iconv -f ISO-8859-1 -t UTF-8 "$f"; fi
    done
    echo
    echo "################################################################################"
    echo "Rust crates"
    echo "################################################################################"
    cargo about generate --locked --fail about.hbs
} > "$out.tmp"
mv "$out.tmp" "$out"
echo "wrote $out ($(wc -c < "$out") bytes)"
