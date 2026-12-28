"""Genera los PDF de prueba. Requiere PyMuPDF."""
from pathlib import Path
import pymupdf as fitz

here = Path(__file__).parent
doc = fitz.open()
p = doc.new_page()
p.insert_text((72, 90), "Análisis clínico", fontsize=22)
p.insert_text((72, 130), "Enlace web", color=(0, 0, 1))
p.insert_text((72, 160), "Ir a la página 3", color=(0, 0, 1))
p.insert_link({"kind": fitz.LINK_URI, "from": fitz.Rect(70, 118, 140, 134), "uri": "https://example.com/"})
for i in range(20):
    p.insert_text((72, 260 + i * 20), f"Línea {i + 1}: texto de ejemplo para seleccionar y copiar.")
w = fitz.Widget()
w.field_name, w.field_type, w.field_value = "nombre", fitz.PDF_WIDGET_TYPE_TEXT, "Campo rellenado"
w.rect = fitz.Rect(72, 190, 260, 212)
w.border_color, w.fill_color = (0, 0, 0), (0.9, 0.95, 1)
p.add_widget(w)
p = doc.new_page()
p.set_rotation(90)
# Con /Rotate 90 el texto se escribe girado para que se lea derecho en pantalla.
p.insert_text(fitz.Point(80, 72) * p.derotation_matrix, "Página girada: ANÁLISIS", fontsize=18, rotate=90)
p = doc.new_page()
p.insert_text((72, 90), "Tercera página, otro analisis", fontsize=18)
doc[0].insert_link({"kind": fitz.LINK_GOTO, "from": fitz.Rect(70, 148, 170, 164), "page": 2, "to": fitz.Point(0, 0)})
doc.save(here / "basico.pdf", garbage=4, deflate=True)
doc.save(here / "clave.pdf", encryption=fitz.PDF_ENCRYPT_AES_256, user_pw="secreta", owner_pw="dueno")
