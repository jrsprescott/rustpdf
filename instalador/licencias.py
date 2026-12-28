"""Reúne en un solo archivo las licencias de todo lo que se distribuye con RustPDF."""
import json, pathlib, subprocess, sys

root = pathlib.Path(__file__).resolve().parent.parent
data = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"],
    cwd=root, check=True, capture_output=True).stdout)
nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
packages = {p["id"]: p for p in data["packages"]}
used, pending = set(), [data["resolve"]["root"]]
while pending:
    node = pending.pop()
    if node not in used:
        used.add(node)
        pending += [d["pkg"] for d in nodes[node]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used.remove(data["resolve"]["root"])

own = (root / "LICENSE").read_text(encoding="utf-8")
parts, texts = [f"RustPDF\n\n{own}\nRustPDF incluye estos componentes de terceros.\n"], {}
def add(title, files):
    parts.append(f"\n{'=' * 78}\n{title}\n{'=' * 78}\n")
    for f in files:
        text = f.read_text("utf-8", errors="replace").strip()
        # Muchos paquetes repiten la misma licencia: se remite a la primera.
        parts.append(f"(Mismo texto que en {texts[text]}.)\n" if text in texts else text + "\n")
        texts.setdefault(text, title)

add("PDFium 162.0.8230", [root / "vendor/pdfium/LICENSE", *sorted((root / "vendor/pdfium/licenses").iterdir())])
add("Tesseract OCR 5.5.6 y sus datos de español e inglés", [root / "vendor/ocr/LICENSE-tesseract.txt"])
add("Leptonica 1.87.0", [root / "vendor/ocr/leptonica-license.txt"])
add("llama.cpp b13741 (motor del asistente) y lo que incluye", sorted((root / "vendor/ia/licencias").iterdir()))
add("Microsoft Visual C++ 14.44 (bibliotecas de ejecución)", [])
parts.append("(c) Microsoft Corporation. Se distribuyen sin cambios, según los términos de redistribución de Visual Studio.\n")
missing = []
apache = next(pathlib.Path(p["manifest_path"]).parent / "license-apache-2.0"
              for p in packages.values() if p["name"] == "windows-core")
for p in sorted((packages[i] for i in used), key=lambda p: p["name"]):
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir()
                   if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "UNLICENSE", "NOTICE")))
    if not files and "Apache-2.0" in (p["license"] or ""):
        # El paquete publicado no trae el texto: se usa la opción Apache 2.0, cuyo texto es común.
        parts.append(f"\n{p['name']}: {', '.join(p['authors'])}. {p['repository'] or ''}\n")
        files = [apache]
    title = f"{p['name']} {p['version']} ({p['license']})"
    if p["name"] == "qrcodegen":
        # La licencia está solo en la cabecera del código.
        header = (folder / "src/lib.rs").read_text("utf-8").split("*/")[0]
        assert "Permission is hereby granted" in header, "cambió la cabecera de qrcodegen"
        add(title, [])
        parts.append("\n".join(l.strip(" /*") for l in header.splitlines()).strip() + "\n")
        continue
    if p["name"] == "alloc-stdlib":
        # Es del mismo repositorio que alloc-no-stdlib, que sí trae el texto.
        sibling = next(q for q in packages.values() if q["name"] == "alloc-no-stdlib")
        assert sibling["repository"] == p["repository"], "ya no comparten repositorio"
        files = [pathlib.Path(sibling["manifest_path"]).parent / "LICENSE"]
    if not files:
        missing.append(p["name"])
    add(title, files)
    if "MPL-2.0" in (p["license"] or ""):
        # La MPL pide decir dónde está el código fuente.
        parts.append(f"\nSe usa sin modificar. Código fuente: https://crates.io/crates/{p['name']}/{p['version']}\n")
pathlib.Path(sys.argv[1]).write_text("".join(parts), "utf-8-sig")
if missing:
    sys.exit(f"Falta el texto de licencia de: {', '.join(missing)}")
print(f"{len(used)} paquetes, todos con su licencia")
