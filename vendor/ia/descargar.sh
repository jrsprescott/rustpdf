#!/usr/bin/env bash
# Trae el motor del asistente: la compilación oficial de llama.cpp para CPU y las bibliotecas de Visual C++.
# No se guarda en el repositorio por su tamaño; instalador/crear.sh comprueba después la huella de cada archivo.
set -euo pipefail
cd "$(dirname "$0")"
zip=$(mktemp -d)/motor.zip; trap 'rm -rf "$(dirname "$zip")"' EXIT
curl -fL -o "$zip" https://github.com/ggml-org/llama.cpp/releases/download/b13741/llama-b13741-bin-win-cpu-x64.zip
echo "dd28a4ee4d7915d3b41505f4d7319091707874d8fdfe9d1420a238f465793b03 *$zip" | sha256sum --check
unzip -jo "$zip" llama-server.exe llama-server-impl.dll llama-common.dll llama.dll ggml.dll ggml-base.dll \
    'ggml-cpu-*.dll' libomp.dll mtmd.dll
redist=$(ls -d "/c/Program Files"*"/Microsoft Visual Studio/"*/*/VC/Redist/MSVC/14.44.*/x64/Microsoft.VC143.CRT | head -1)
cp "$redist"/{msvcp140.dll,vcruntime140.dll,vcruntime140_1.dll} .
