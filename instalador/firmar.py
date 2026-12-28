"""Crea dist/actualizacion.txt, que anuncia una versión a los programas ya instalados.

Se publica en GitHub junto al MSI. La clave privada no está en el repositorio: sin ella no se pueden anunciar
versiones. Uso: python instalador/firmar.py [clave.pem]
"""
import hashlib
import pathlib
import re
import subprocess
import sys

RAIZ = pathlib.Path(__file__).resolve().parent.parent


def anunciar(version, datos, clave):
    texto = f"version={version}\nbytes={len(datos)}\nsha256={hashlib.sha256(datos).hexdigest()}\n"
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(clave)], input=texto.encode(),
                         check=True, capture_output=True).stdout
    # DER: 30 largo, 02 largo R, 02 largo S. Windows pide R y S seguidos, de 32 bytes cada uno.
    r = der[4:4 + der[3]]
    s = der[4 + der[3] + 2:]
    return texto + "firma=" + "".join(f"{int.from_bytes(n, 'big'):064x}" for n in (r, s)) + "\n"


if __name__ == "__main__":
    clave = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path.home() / ".rustpdf" / "clave-actualizaciones.pem"
    publica = subprocess.run(["openssl", "ec", "-in", str(clave), "-pubout", "-outform", "DER"],
                             check=True, capture_output=True).stdout[-64:].hex()
    codigo = re.sub(r"\\\s+", "", (RAIZ / "src/update.rs").read_text(encoding="utf-8"))
    if publica not in codigo:
        sys.exit("Esta clave no es la que reconoce el programa")
    version = re.search(r'^version = "(.+)"', (RAIZ / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    msi = RAIZ / "dist" / f"RustPDF-{version}-x64.msi"
    (RAIZ / "dist/actualizacion.txt").write_text(anunciar(version, msi.read_bytes(), clave), encoding="ascii", newline="\n")
    print("dist/actualizacion.txt anuncia la", version)
