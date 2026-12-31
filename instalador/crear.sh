#!/usr/bin/env bash
# Compila la entrega en dist\ y crea el MSI. Uso: WIX=<carpeta con candle.exe y light.exe> instalador/crear.sh
set -euo pipefail
cd "$(dirname "$0")/.."
wix=${WIX:?indica en WIX la carpeta de WiX 3.14}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# Los binarios ajenos deben ser los revisados; al actualizarlos se renueva esta lista a propósito.
(cd vendor && sha256sum --check --strict --quiet ../instalador/componentes.sha256)
# Sin las rutas de quien compila; al definir RUSTFLAGS hay que repetir lo de .cargo/config.toml.
casa=$(cygpath -w "$HOME")
export RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$casa\\.cargo=cargo --remap-path-prefix=$casa\\.rustup=rustup"
exe=$(cargo build --release --locked --workspace --message-format=json-render-diagnostics | python -c '
import json, sys
m = [json.loads(l) for l in sys.stdin]
exes = [x["executable"] for x in m if x.get("executable")]
print(next(e for e in exes if e.endswith("rustpdf.exe")))
print(next(e for e in exes if e.endswith("rustpdf-consola.exe")))
print([f for x in m for f in x.get("filenames", []) if f.endswith("rustpdf_vista.dll")][-1])')
{ read -r exe; read -r consola; read -r vista; } <<< "${exe//$'\r'/}"
mkdir -p dist/ocr dist/ia
cp "$exe" "$vista" vendor/pdfium/pdfium.dll dist/
cp "$consola" dist/rustpdf.com
cp vendor/ocr/{tesseract.exe,spa.traineddata,eng.traineddata} dist/ocr/
cp vendor/ia/*.{exe,dll} dist/ia/
if grep -aqF "$casa" dist/*.{com,exe,dll} dist/ocr/*.exe dist/ia/*; then echo "Hay rutas personales en la entrega"; exit 1; fi
# Nada de lo que se entrega puede depender de algo que falte en una PC recién instalada.
PYTHONUTF8=1 python instalador/dependencias.py dist
python instalador/licencias.py dist/licencias.txt
obj=$(mktemp -d); trap 'rm -rf "$obj"' EXIT
raiz=$(cygpath -w "$PWD")
"$wix/candle.exe" -nologo -arch x64 "-dVersion=$version" "-dRaiz=$raiz" "-dDist=$raiz\\dist" \
    -out "$(cygpath -w "$obj")\\rustpdf.wixobj" instalador/rustpdf.wxs
"$wix/light.exe" -nologo -ext WixUIExtension -cultures:es-es -spdb \
    -out "dist/RustPDF-$version-x64.msi" "$(cygpath -w "$obj")\\rustpdf.wixobj"
ls -la "dist/RustPDF-$version-x64.msi"
