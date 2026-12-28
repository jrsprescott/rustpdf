"""Crea los iconos de Windows a partir de recursos/logo.png y recursos/icono.png.

Los tamaños pequeños (hasta 32 píxeles) se dibujan aparte, sin los detalles que ahí no se distinguen.
Necesita Pillow y Microsoft Edge. Uso: python recursos/iconos/crear.py
"""
import pathlib
import subprocess
import tempfile
from PIL import Image, ImageChops, ImageDraw, ImageFilter

RECURSOS = pathlib.Path(__file__).resolve().parent.parent
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
TINTES = """<defs>
<linearGradient id="fondo" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0038B4"/><stop offset="1" stop-color="#001B66"/></linearGradient>
<linearGradient id="hoja" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFFFFF"/><stop offset="1" stop-color="#F0F3FF"/></linearGradient>
<linearGradient id="oxido" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FF9A00"/><stop offset="1" stop-color="#FF7200"/></linearGradient>
<linearGradient id="letra" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0052D0"/><stop offset="1" stop-color="#0036AC"/></linearGradient>
</defs>"""
PROGRAMA = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="16 -.5 285 285">{TINTES}
<rect x="16" y="-.5" width="285" height="285" rx="58" fill="url(#fondo)"/>
<g transform="translate(158.5 142) scale(1.27) translate(-177.5 -158.5)">
<path fill="url(#hoja)" d="M107 66H211L265 115V234a17 17 0 0 1-17 17H107a17 17 0 0 1-17-17V83a17 17 0 0 1 17-17Z"/>
<path fill="url(#oxido)" d="M211 66 265 115H225a14 14 0 0 1-14-14Z"/>
<path fill="url(#letra)" d="M118 122H190a42 42 0 0 1 42 42c0 18-10 32-26 39L238 251H197L153 208V251H118V179H181a13 13 0 0 0 0-26H118Z"/></g></svg>"""
HOJA = 'd="M36 14H179L233 65V232a30 30 0 0 1-30 22H36a30 30 0 0 1-22-30V36a30 30 0 0 1 22-22Z"'
DOCUMENTO = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="-4.5 6 256 256">{TINTES}
<path fill="url(#hoja)" {HOJA}/><path fill="url(#letra)" d="M14 222H233V232a30 30 0 0 1-30 22H44a30 30 0 0 1-30-30Z"/>
<path fill="none" stroke="#7C9CCB" stroke-width="16" stroke-linejoin="round" {HOJA}/>
<path fill="url(#oxido)" d="M179 6 241 65H193a14 14 0 0 1-14-14Z"/>
<g transform="translate(120 128) scale(1.18) translate(-123 -116.5)">
<path fill="url(#letra)" d="M60 53H138a39 39 0 0 1 39 39c0 17-9 30-24 36L192 174q3 6-4 6H140q-6 0-9-5L85 112H134a13 13 0 0 0 0-28H60q-6 0-6-6V59q0-6 6-6Z"/>
<path fill="url(#oxido)" d="M85 112 130 175q3 5-3 5H60q-6 0-6-6V143a31 31 0 0 1 31-31Z"/></g></svg>"""


def recortar(nombre, fondo_verde):
    """Quita el fondo liso y deja el dibujo centrado en un cuadrado."""
    imagen = Image.open(RECURSOS / nombre).convert("RGB")
    if fondo_verde:
        rojo, verde, azul = imagen.split()
        sobra = ImageChops.subtract(verde, ImageChops.lighter(rojo, azul))
        dentro = sobra.point(lambda v: 0 if v > 24 else 255)
    else:
        marca = imagen.copy()
        for esquina in ((0, 0), (imagen.width - 1, 0), (0, imagen.height - 1), (imagen.width - 1, imagen.height - 1)):
            ImageDraw.floodfill(marca, esquina, (255, 0, 255), thresh=60)
        dentro = ImageChops.difference(marca, Image.new("RGB", marca.size, (255, 0, 255))).convert("L")
        dentro = dentro.point(lambda v: 255 if v else 0)
    # Se come el filo, que mezcla el fondo con el dibujo.
    dentro = dentro.filter(ImageFilter.MinFilter(9)).filter(ImageFilter.GaussianBlur(1))
    imagen.putalpha(dentro)
    imagen = imagen.crop(dentro.point(lambda v: 255 if v > 127 else 0).getbbox())
    lado = max(imagen.size)
    cuadro = Image.new("RGBA", (lado, lado))
    cuadro.paste(imagen, ((lado - imagen.width) // 2, (lado - imagen.height) // 2))
    return cuadro


def dibujar(svg, carpeta):
    pagina, salida = carpeta / "icono.html", carpeta / "icono.png"
    pagina.write_text(f"<style>*{{margin:0}}svg{{display:block;width:1024px;height:1024px}}</style>{svg}", encoding="utf-8")
    subprocess.run([EDGE, "--headless=new", "--disable-gpu", f"--user-data-dir={carpeta / 'perfil'}", "--hide-scrollbars",
                    "--default-background-color=00000000", "--window-size=1024,1024", f"--screenshot={salida}",
                    pagina.as_uri()], check=True, capture_output=True, timeout=60)
    with Image.open(salida) as imagen:
        return imagen.convert("RGBA")


with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporal:
    for nombre, original, verde, svg in (("rustpdf", "logo.png", False, PROGRAMA), ("documento", "icono.png", True, DOCUMENTO)):
        grande, chico = recortar(original, verde), dibujar(svg, pathlib.Path(temporal))
        capas = [(chico if n <= 32 else grande).resize((n, n), Image.LANCZOS) for n in (256, 128, 96, 64, 48, 40, 32, 24, 20, 16)]
        capas[0].save(RECURSOS / f"{nombre}.ico", sizes=[c.size for c in capas], append_images=capas[1:])
        capas[0].save(RECURSOS / "iconos" / f"{nombre}.png", optimize=True)
