#!/usr/bin/env bash
# Pruebas rápidas: PDFium no admite concurrencia dentro de un proceso, así que cada grupo va en el suyo.
# Uso: tests/probar.sh            (con «firma» como argumento incluye docs/DOC CON FIRMA DIGITAL.pdf)
cd "$(dirname "$0")/.." || exit 1
exe=$(cargo test --no-run 2>&1 | tee /dev/stderr | sed -n 's/.*(\(.*rustpdf-[0-9a-f]*\.exe\)).*/\1/p' | tail -1)
[ -x "$exe" ] || exit 1
extra=(); [ "$1" = firma ] && extra=(--include-ignored --skip real_file)
pids=()
"$exe" convert:: & pids+=($!)
"$exe" pdfium:: & pids+=($!)
"$exe" worker::tests::s "${extra[@]}" & pids+=($!)
"$exe" worker::tests::r & pids+=($!)
"$exe" worker:: --skip worker::tests::s --skip worker::tests::r & pids+=($!)
"$exe" batch:: compare:: crypt:: & pids+=($!)
[ "$1" = firma ] && { "$exe" signature:: --include-ignored & pids+=($!); }
"$exe" comments:: links:: sign:: & pids+=($!)
"$exe" compress:: & pids+=($!)
"$exe" cleanup:: archive:: audit:: numbering:: headings:: & pids+=($!)
"$exe" --skip compress:: --skip cleanup:: --skip archive:: --skip audit:: --skip numbering:: --skip headings:: --skip convert:: --skip pdfium:: --skip worker:: --skip batch:: --skip compare:: --skip crypt:: --skip comments:: --skip links:: --skip sign:: & pids+=($!)
code=0; for p in "${pids[@]}"; do wait "$p" || code=1; done; exit $code
