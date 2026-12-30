# Proyectos de GitHub revisados

Consulta del 27 de diciembre de 2026, a partir de los README, los `Cargo.toml` y las versiones publicadas.
No se compilaron ni se midieron. No se copió código de ninguno.

| Proyecto | Licencia | Estrellas | Qué es | Qué aporta |
|---|---|---|---|---|
| [CotaPDF](https://github.com/robexe7/cotapdf) | MIT | 88 | Visor con motor propio, ejecutable de 6 MB | Separar motor, núcleo e interfaz; mide y edita, más de lo que hace falta |
| [Darkline](https://github.com/anomalyco/darkline) | MIT/Apache | 1962 | Lector y editor completo | Límites contra PDF maliciosos; dibujo por zonas |
| [PdfCraft](https://github.com/storytold/pdfcraft) | MIT/Apache | 24665 | Alternativa completa a Acrobat | Referencia si algún día se quiere editar |
| [Miro](https://github.com/vincent-uden/miro) | AGPL-3.0 | 572 | Visor con atajos configurables | Recarga automática, historial de saltos. Solo ideas |
| [SumatraPDF](https://github.com/sumatrapdfreader/sumatrapdf) | GPL-3.0 | 18370 | Visor ligero clásico en C | Interfaz mínima. Solo ideas |
| [hayro](https://github.com/LaurenzV/hayro) | MIT/Apache | 946 | Motor PDF en Rust puro | Posible sustituto de PDFium; aún mejora robustez y rendimiento |
| [pdfium-render](https://github.com/ajrcarey/pdfium-render) | MIT/Apache | 740 | Enlace Rust a PDFium | Se prefirió uno propio con solo las funciones necesarias |
| [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) | MIT | 1549 | PDFium ya compilado | **Es el motor que se usa** |

GPL y AGPL obligarían a publicar RustPDF con la misma licencia si se distribuyera con código suyo.

## Decisiones

- **PDFium como motor.** Es el de Chrome: abre prácticamente todo. Un motor en Rust puro es más joven.
- **Interfaz Win32 directa.** Un panel con egui ocupaba unos 126 MB en RustSweep.
- **Sin JavaScript** y sin abrir programas desde enlaces, por seguridad.

## Menú

Revisión del 30 de diciembre de 2026 de los manuales de [Nitro 26](https://media.trustradius.com/product-downloadables/TJ/S2/ZXE31695O2RU.pdf),
[Foxit](https://cdn01.foxitsoftware.com/pub/foxit/manual/phantom/en_us/foxit-pdf-editor-quick-guide-2026.2.pdf),
[PDF-XChange](https://help.pdf-xchange.com/pdfxe9/tabs-guide_ed.html) y
[PDFelement 12](https://pdf.wondershare.com/pdfelement/PDFelement-v12-user-guide-win.pdf).

- Cada pestaña es un tipo de tarea y cada función está en una sola. «Inicio» repite las más usadas, como en PDF-XChange.
- Encabezados, marcas de agua y numeración van con las páginas, como en Foxit y PDF-XChange.
- Censurar y quitar datos ocultos van juntos, como en Nitro 26 y Foxit.
- Los grupos muestran su nombre. Si falta sitio, los rótulos se quitan de derecha a izquierda, como en Nitro 26.

Una prueba impide que una función aparezca en dos pestañas o con dos nombres.

## Ideas pendientes

Lo que ofrecen otros programas y RustPDF todavía no, por orden de utilidad para una oficina pública:

1. **Sello de tiempo en la firma digital (PAdES-T) y datos de validación.** Hoy la firma es de nivel B.
2. **Ordenar páginas arrastrando las miniaturas.** Ahora se usan «Subir» y «Bajar» (Foxit, pdfarranger, Paperbat).
3. **Crear formularios rellenables** y detectar los campos de uno plano. Ahora solo se rellenan (Foxit, PDF-XChange, KillerPDF).
4. **Editar por párrafos**, no solo por líneas (KillerPDF).
5. **Combinar una plantilla con una hoja de Excel** para generar muchos documentos (KillerPDF).
6. **Comparar dos versiones lado a lado**; hoy se marcan los cambios sobre una (KillerPDF, Open PDF Studio).
7. **Firmar el código del instalador**, para que Windows no muestre «Editor desconocido».
8. **Permisos en la contraseña**: impedir imprimir o copiar (Paperbat, Foxit).
9. **Copiar una zona de la página como imagen.**
10. **Reabrir los documentos de la última sesión** y dividir la ventana en dos (KillerPDF).
11. **Uso desde la línea de órdenes** para tareas programadas (KillerPDF, Paperbat).
