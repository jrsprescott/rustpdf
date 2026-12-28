# RustPDF

Lector y editor de PDF ligero para Windows 10 y 11 (64 bits), escrito en Rust. Trabaja en el propio equipo: no pide
cuenta ni envía documentos. Se conecta en dos casos: para descargar una fuente de Google Fonts, preguntando antes, y para
consultar a la entidad emisora si anuló el certificado de un documento firmado (envía solo el número del certificado).

## Instalación

| Caso | Cómo |
|---|---|
| Una PC | Abrir `dist\RustPDF-1.2.0-x64.msi` (pide administrador e instala para todos los usuarios) |
| Muchas PC, sin ventanas | `msiexec /i RustPDF-1.2.0-x64.msi /qn` |
| Actualizar | Instalar el MSI nuevo encima; reemplaza la versión anterior |
| Desinstalar | *Configuración → Aplicaciones*, o `msiexec /x RustPDF-1.2.0-x64.msi /qn` |
| Sin instalar | Copiar `rustpdf.exe`, `pdfium.dll` y la carpeta `ocr` juntos (sin vista previa en el Explorador) |

Windows no permite que un instalador se ponga como lector predeterminado. El usuario lo elige en *Abrir con → Siempre*.
En una red con dominio se puede fijar con la directiva «Establecer un archivo de configuración de asociaciones
predeterminadas» y `instalador\asociaciones.xml`.

El MSI no lleva firma de código, así que Windows puede mostrar «Editor desconocido».

## Qué hace

| Pestaña | Funciones |
|---|---|
| Inicio | Seleccionar, guardar, imprimir, firma dibujada o por imagen, rellenar formularios, reconocer texto (OCR), buscar en una carpeta |
| Comentar | Resaltar, subrayar, tachar, nota, texto, llamada, lápiz, formas, borrador |
| Editar | Cambiar una línea de texto, agregar texto e imágenes, mover y borrar objetos, marca de agua, numerar, foliar |
| Páginas | Insertar, eliminar, extraer, girar, mover, fusionar, dividir, ajustar a A4, recortar márgenes, 2 o 4 por hoja, comparar versiones, reparar |
| Convertir | PDF a Word, Excel, PowerPoint, JPG y texto; Office e imágenes a PDF; escanear, trabajo por lotes, comprimir |
| Escaneos | Escanear, limpiar (hojas en blanco, torcidas o giradas, intercalar reversos), separar lotes con hojas QR, vigilar una carpeta |
| Expediente | Armar expediente con carátula, índice y folios; marcadores, propiedades, adjuntos, datos ocultos, PDF/A, informe de accesibilidad |
| Proteger | Censurar zonas, búsquedas o datos personales; poner y quitar contraseña |
| Vista | Una o dos páginas, sepia, nocturno, desplazamiento automático, modo lectura, registro de errores |

- **Documentos con firma digital:** se comprueba la firma y se abren en solo lectura. Se pueden imprimir, convertir y
  copiar sin alterarlos. Se avisa si se añadió contenido después de firmar y si el certificado fue revocado. La fecha
  que se muestra es la que declara el firmante, no la de un sello de tiempo.
- **Censura:** borra de verdad lo marcado. La página pasa a ser una imagen con su texto visible buscable, y del documento
  se quitan también autor, índice, adjuntos y formularios. Si la página usa plantillas o campos, que otras páginas
  podrían compartir, todo el documento pasa a imagen. La búsqueda de datos personales solo sugiere: revisa siempre.
- **Comprimir:** cinco niveles, con el tamaño aproximado de cada uno para ese documento antes de elegir. «Sin pérdida» no
  cambia ninguna imagen; «Blanco y negro» quita el color y conviene solo para texto. Siempre crea una copia.
- **Expediente:** por defecto folia arriba a la derecha, desde 000001 y de la primera a la última página, sin contar la
  carátula ni el índice. El primer folio y el orden se eligen al crearlo: confirma lo que pide la norma de la entidad.
- **Separar por QR:** las hojas se crean en «Hojas QR» y se ponen delante de cada documento. En el nombre se puede usar
  `{codigo}`, `{archivo}`, `{n}`, `{fecha}` y `{año}`.
- **Vigilar carpeta:** procesa lo que llegue mientras RustPDF esté abierto. No toca los originales ni lo que ya estaba.
- **PDF/A:** crea una copia PDF/A-2b, pensada para escaneos y archivos hechos con RustPDF. Si algo no se puede adaptar
  (fuentes sin incrustar, colores CMYK, adjuntos, capas), lo dice y no crea el archivo. No valida: para una entrega
  formal, comprueba la copia con veraPDF.
- **Datos ocultos:** quita autor, historial, comentarios, adjuntos y programas. No sustituye a la censura.
- **Reparar:** guarda lo que se pueda leer en otro archivo; el dañado se conserva.
- **Vista previa en el Explorador:** funciona cuando RustPDF es el lector predeterminado (Alt+P muestra el panel).
- **Contraseña:** cifrado AES de 256 bits en una copia. No se puede recuperar si se olvida.
- **Recuperación:** 45 segundos después de un cambio se guarda una copia en `%LOCALAPPDATA%\RustPDF`, que se borra al guardar o
  cerrar bien. Tras un cierre inesperado, el programa ofrece recuperarla.
- **Registro de errores:** `%LOCALAPPDATA%\RustPDF\registro.txt`, sin nombres, rutas ni contenido de documentos.
- **Firmas guardadas:** cifradas con la cuenta de Windows de cada usuario; otra cuenta u otro equipo no puede abrirlas.
- **Escanear** usa los escáneres que Windows reconoce (WIA).
- **Accesibilidad:** todo se maneja con el teclado (F6 o Tab, Intro y Esc) y funciona con lectores de pantalla.
- **Word, Excel y PowerPoint a PDF** usan el Microsoft Office instalado. Lo demás no necesita nada más.
- **PDF a Word** no incluye comentarios ni sellos añadidos sobre la página.

## Atajos

| Acción | Atajo |
|---|---|
| Abrir / guardar / guardar como / imprimir | Ctrl+O / Ctrl+S / Ctrl+Mayús+S / Ctrl+P |
| Deshacer / rehacer | Ctrl+Z / Ctrl+Y |
| Buscar (ignora mayúsculas y tildes) | Ctrl+F, F3, Mayús+F3 |
| Buscar en una carpeta | Ctrl+Mayús+F |
| Copiar / seleccionar la página | Ctrl+C / Ctrl+A |
| Zoom | Ctrl+rueda, Ctrl++, Ctrl+- |
| Página completa / tamaño real / ajustar al ancho | Ctrl+0 / Ctrl+1 / Ctrl+2 |
| Página anterior / siguiente | Ctrl+RePág / Ctrl+AvPág |
| Pasar entre documentos / cerrar uno | Ctrl+Tab, Ctrl+Mayús+Tab / Ctrl+W |
| Recorrer los botones | F6, Tab, flechas; Intro para pulsar |
| Cancelar un trabajo | Esc |
| Girar la vista / pantalla completa | Ctrl+R / F11 |

## Desarrollo

```sh
tests/probar.sh                                  # todas las pruebas, en unos segundos
cargo build --profile rapido                     # para ver cambios de la interfaz
WIX=<carpeta de WiX 3.14> instalador/crear.sh    # deja la entrega y el MSI en dist
```

Las pruebas que necesitan Office, Internet o una impresora están marcadas `ignored` y dicen qué requieren.
Para depurar sin robar el foco: `RUSTPDF_POS=x,y`, en píxeles físicos.

| Archivo | Responsabilidad |
|---|---|
| `src/pdfium/` | Acceso seguro a `pdfium.dll`: lectura y edición |
| `src/worker.rs` | Hilo que posee el documento: dibuja, cambia, guarda, convierte |
| `src/convert.rs`, `office.rs`, `tables.rs` | Conversiones y detección de tablas |
| `src/ocr.rs`, `signature.rs`, `fonts.rs`, `print.rs` | OCR, firmas digitales, fuentes, impresión |
| `src/batch.rs`, `compare.rs`, `scan.rs` | Lotes, comparación de versiones, escáner |
| `src/orders.rs` | Encargos sobre una copia del documento, en otro hilo |
| `src/objects.rs`, `compress.rs`, `raster.rs`, `resize.rs` | Estructura interna del PDF, compresión, imágenes, tamaño de página |
| `src/cleanup.rs`, `lots.rs`, `watch.rs`, `finder.rs` | Limpieza de escaneos, lotes con QR, carpeta vigilada, búsqueda en carpetas |
| `src/dossier.rs`, `details.rs`, `archive.rs`, `sfnt.rs`, `audit.rs`, `repair.rs` | Expedientes, propiedades y adjuntos, PDF/A, accesibilidad, reparación |
| `vista/` | Vista previa del Explorador (DLL aparte) |
| `src/crypt.rs`, `stamps.rs`, `recovery.rs`, `log.rs` | Contraseñas, firmas guardadas, copias de recuperación, registro |
| `src/access.rs` | Lectores de pantalla |
| `src/app/`, `ribbon.rs`, `gfx.rs`, `theme.rs` | Interfaz: estado, cinta, dibujo y temas |
| `src/main.rs` | Ventana, diálogos y teclado |

PDFium 162.0.8230 (sin JavaScript) procede de `bblanchon/pdfium-binaries`. Tesseract 5.5.6 se compila con
`vendor/ocr/compilar-tesseract.sh`. Las licencias se reúnen en `dist\licencias.txt`.
