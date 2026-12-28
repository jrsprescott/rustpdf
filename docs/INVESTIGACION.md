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

## Ideas pendientes

1. Índice lateral (marcadores del PDF).
2. Recordar la última página de cada documento y los archivos recientes.
3. Modo oscuro para las páginas.
4. Rellenar formularios.
5. Recarga automática si el archivo cambia.
6. Abrir imágenes, para reemplazar también el visor de fotos.
