<img src="recursos/iconos/rustpdf.png" alt="Logo de RustPDF" width="96">

# RustPDF

Lector y editor de PDF ligero para Windows 10 y 11 (64 bits), escrito en Rust. Trabaja en el propio equipo: no pide
cuenta ni envía documentos. Solo se conecta para descargar lo que se le pida (una fuente de Google Fonts, un idioma del
reconocimiento de texto o de la traducción, o los modelos del asistente y de la letra manuscrita) y para consultar a la entidad emisora si anuló el certificado de un
documento firmado (envía solo el número del certificado). Si se activa la hora certificada, envía al servicio elegido
una huella de la firma, nunca el documento.

## Instalación

| Caso | Cómo |
|---|---|
| Una PC | Descargar `RustPDF-1.12.0-x64.msi` de [Releases](https://github.com/jrsprescott/rustpdf/releases) y abrirlo (pide administrador e instala para todos los usuarios) |
| Muchas PC, sin ventanas | `msiexec /i RustPDF-1.12.0-x64.msi /qn` |
| Actualizar | Pulsar «Actualizar» en el aviso, o instalar el MSI nuevo encima; reemplaza la versión anterior |
| Sin avisos de versiones nuevas | `msiexec /i RustPDF-1.12.0-x64.msi /qn ACTUALIZAR=0` (se recuerda en las siguientes; `ACTUALIZAR=1` los devuelve) |
| Sin icono en el escritorio | `msiexec /i RustPDF-1.12.0-x64.msi /qn ESCRITORIO=0` (se recuerda en las siguientes; `ESCRITORIO=1` lo devuelve) |
| Desinstalar | *Configuración → Aplicaciones*, o `msiexec /x RustPDF-1.12.0-x64.msi /qn` |
| Sin instalar | Copiar `rustpdf.exe`, `pdfium.dll` y las carpetas `ocr` e `ia` juntos (sin vista previa en el Explorador) |

Al abrirse, y como mucho una vez al día, RustPDF pregunta a GitHub si hay una versión nueva y lo muestra en una franja
azul. **Nada se descarga ni se instala sin pulsar «Actualizar»**, y Windows pide permiso de administrador. No se envía
ningún dato del usuario ni de sus documentos. Cada persona puede quitar el aviso en *Herramientas → Actualizar*. Solo se
aceptan versiones firmadas con la clave del proyecto, que no está en GitHub.

Windows no permite que un instalador se ponga como lector predeterminado. El usuario lo elige en *Abrir con → Siempre*.
En una red con dominio se puede fijar con la directiva «Establecer un archivo de configuración de asociaciones
predeterminadas» y `instalador\asociaciones.xml`.

El instalador trae todo lo que el programa necesita, también las bibliotecas de Visual C++: no hay que instalar nada
antes. Al crearlo se comprueba cada ejecutable. Solo quedan fuera, por ser opcionales, el modelo del
asistente (1,2 GB), el complemento para leer letra manuscrita (0,6 GB más) y los idiomas de la traducción (unos 70 MB
cada uno).

El MSI no lleva firma de código, así que Windows puede mostrar «Editor desconocido».

## Qué hace

Cada función está en una sola pestaña, según lo que se quiere hacer. «Inicio» repite las más usadas.

| Pestaña | Funciones |
|---|---|
| Inicio | Mano, seleccionar, abrir, guardar, imprimir y lo más usado de las demás pestañas |
| Editar | Cambiar una línea o un párrafo de texto, buscar y reemplazar; crear campos rellenables o detectarlos en un formulario impreso; agregar texto con la fuente, el tamaño y el color que elijas, subrayado, tachado, alineado o justificado, con viñetas o numeración, interlineado y cambio de mayúsculas; imágenes sin fondo y enlaces; mover, editar con doble clic y borrar lo insertado; fijar cambios |
| Comentar | Resaltar, subrayar, tachar, nota, llamada, lista de comentarios, lápiz, formas, borrador, medir distancias y áreas con el tamaño de letra que elijas |
| Páginas | Unir PDF y separarlo por páginas o por rangos (1-3, 4-8); insertar, quitar, extraer, girar y mover hojas (también arrastrando las miniaturas); encabezado y pie, marca de agua, numerar (1, a, A, i, I; «Página 1 de 9»), ajustar a A4, recortar márgenes, 2 o 4 por hoja |
| Convertir | PDF a Word, Excel, PowerPoint, JPG, texto y PDF/A; Office e imágenes a PDF; copiar una zona como imagen |
| Firmar | Firma dibujada o con imagen y sello; firmar uno o varios documentos con certificado o DNI electrónico; hora certificada; validar firmas |
| Proteger | Poner y quitar contraseña, impedir imprimir o copiar; censurar zonas, búsquedas o datos personales; quitar datos ocultos; revisar si trae contenido peligroso |
| Escaneos | Escanear, limpiar (hojas en blanco, torcidas o giradas, intercalar reversos), reconocer texto (OCR), leer letra manuscrita, elegir los idiomas, separar lotes con hojas QR, vigilar una carpeta |
| Expediente | Armar expediente con carátula, índice y folios; foliar con números, letras o romanos, revisar la numeración; tabla de contenido e índice de tablas y figuras con cuatro diseños; marcadores a mano o automáticos |
| Herramientas | Comprimir, comparar versiones lado a lado, traducir, asistente; propiedades, adjuntos, informe de accesibilidad; buscar en una carpeta, trabajo por lotes, reunir formularios en Excel, rellenar un documento con cada fila de un Excel, reparar; idioma, actualizaciones y registro de errores |
| Vista | Zoom, una o dos páginas, dos ventanas, reabrir lo último, sepia, nocturno, leer en voz alta, desplazamiento automático, presentación a pantalla completa, modo lectura |

- **Elementos insertados:** el panel «Elementos» reúne los textos, imágenes, firmas, sellos, dibujos y notas del
  documento. Desde él, o con doble clic en la página, se vuelven a editar, también después de guardar.
- **Documentos con firma digital:** se comprueba la firma y se abren en solo lectura. Se pueden imprimir, convertir y
  copiar sin alterarlos. Se avisa si se añadió contenido después de firmar y si el certificado fue revocado. Si la firma
  no lleva sello de tiempo, la fecha es la que declara el firmante.
- **Validar firmas:** crea un informe de cada firma. Es una ayuda: no es un validador oficial ni sustituye al que pida la
  entidad.
- **Firma digital:** usa los certificados instalados en Windows, también el del DNI electrónico si su lector y su programa
  están instalados. Windows pide el PIN; RustPDF nunca ve la clave. Crea una copia firmada (PAdES básico, SHA-256) y la
  comprueba antes de guardarla. La firma visible puede llevar un logo propio: un PNG o JPG de 64 píxeles por lado como
  mínimo, que se ajusta a su recuadro. «Hora certificada» añade el sello de
  tiempo del servicio que se elija; por defecto está apagada. **No añade datos de validación a largo plazo**: confirma
  si la entidad o el trámite exigen algo más.
- **Varias firmas:** un documento ya firmado admite otra firma y las anteriores siguen siendo válidas; lo demás sigue en
  solo lectura. No se firma si una firma anterior no es válida o si quien lo certificó lo prohíbe. «Firmar varios» firma
  de una vez muchos archivos con el PIN escrito una sola vez, y se detiene si el PIN o la tarjeta fallan.
- **Índice automático:** crea los marcadores a partir de los títulos, según su letra y su numeración. En un documento
  escaneado depende de la calidad del texto reconocido: revísalo.
- **Revisar folios:** señala los números que faltan, se repiten o están fuera de su sitio. Solo conoce los números que
  puede leer como texto: no reemplaza a la revisión del fedatario ni ve un folio escrito a mano.
- **Buscar una función (Ctrl+K):** se escribe lo que se quiere hacer, como «foliar» o «reducir peso», y lleva al botón.
- **Traducir:** muestra la traducción del texto seleccionado, o traduce el documento entero a un PDF con el mismo diseño, a un PDF con el
  original y la traducción alternados, o a Word. En español, inglés, portugués, francés, alemán o italiano, en el propio equipo. Usa
  los modelos libres de Firefox, que se descargan la primera vez. Es una traducción automática: revísala siempre, sobre todo
  los nombres propios, que a veces altera. El texto
  girado o agrupado dentro de un dibujo se queda sin traducir, y se avisa. En un escaneo hay que usar antes «Reconocer texto».
- **Letra manuscrita:** pasa a texto lo escrito a mano, en el propio equipo. Descarga la primera vez 1,8 GB (0,6 GB si ya está
  el modelo «Ligero» del asistente) y necesita unos 4 GB de memoria libre. Tarda uno o varios minutos por página. En nuestras pruebas falló
  en pocas letras con escritura actual y clara, y en casi una de cada tres con documentos antiguos: compárala siempre con el original.
- **Formularios a Excel:** reúne lo escrito en muchos formularios PDF en una hoja, con una fila por archivo y una columna por
  campo. Solo lee campos rellenables; los archivos con problemas quedan anotados.
- **Crear formularios:** con «Campo» se arrastra donde irá un texto, una casilla o una lista. «Detectar campos» los crea a
  partir de las líneas y casillas de un formulario impreso: revísalos, porque puede equivocarse. No lee escaneos.
- **Rellenar desde Excel:** crea un PDF por cada fila. La primera fila lleva los títulos: cada columna rellena el campo que
  se llama igual o la marca `{Columna}` escrita en el documento. Un número pierde los ceros de la izquierda si en Excel
  no está guardado como texto, como pasa con algunos DNI.
- **Editar párrafo:** el texto se reparte de nuevo por los renglones. El párrafo queda con un solo tipo de letra.
- **Comparar:** crea un PDF con la versión anterior y la nueva lado a lado, o con las marcas sobre la nueva. Compara el texto,
  no las imágenes.
- **Buscar y reemplazar:** cambia el texto dentro de cada línea. No cambia lo que está partido entre dos líneas ni lo que es
  imagen, y avisa de cuántos casos quedaron sin cambiar.
- **Medir:** elige primero la escala del plano en «Comentar → Escala». El resultado depende de que el PDF conserve su tamaño real.
- **Leer en voz alta:** usa las voces instaladas en Windows, sin Internet.
- **Asistente:** resume el documento y responde preguntas citando la página. Las preguntas habituales se pueden guardar. Funciona en el propio equipo, con llama.cpp;
  el documento no sale de él. La primera vez hay que descargar un modelo: «Ligero» (1,2 GB, para PC con 8 GB de memoria)
  o «Preciso» (2,6 GB, para PC con 16 GB). Sin Internet se puede copiar el archivo `.gguf` en una memoria USB y elegir «Usar
  un modelo ya descargado», o dejarlo en la carpeta `ia` del programa para todos los usuarios. Puede equivocarse.
- **Sellos:** RECIBIDO, APROBADO y otros, con fecha, número que avanza solo, oficina y responsable. Es una marca visible:
  no reemplaza a la firma ni a la certificación del fedatario.
- **Contenido peligroso:** al abrir un PDF se avisa si trae programas, archivos ejecutables, envío de datos o enlaces que
  dicen una cosa y abren otra. RustPDF no ejecuta nada de eso y puede quitarlo; en los firmados solo avisa.
- **Idiomas:** el programa está en español, inglés, portugués, francés, alemán e italiano (las traducciones se hicieron con
  ayuda de IA). El reconocimiento de texto trae español e inglés; los demás se descargan en «Escaneos → Idiomas a leer».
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
- **Contraseña:** cifrado AES de 256 bits en una copia. No se puede recuperar si se olvida. También puede impedir imprimir o
  copiar; los programas de PDF lo respetan, pero nada impide una foto de la pantalla. RustPDF respeta esos permisos.
- **Recuperación:** 45 segundos después de un cambio se guarda una copia en `%LOCALAPPDATA%\RustPDF`, que se borra al guardar o
  cerrar bien. Tras un cierre inesperado, el programa ofrece recuperarla.
- **Registro de errores:** `%LOCALAPPDATA%\RustPDF\registro.txt`, sin nombres, rutas ni contenido de documentos.
- **Firmas guardadas:** cifradas con la cuenta de Windows de cada usuario; otra cuenta u otro equipo no puede abrirlas.
- **Escanear** usa los escáneres que Windows reconoce (WIA).
- **Accesibilidad:** todo se maneja con el teclado (F6 o Tab, Intro y Esc) y funciona con lectores de pantalla.
- **Word, Excel y PowerPoint a PDF** usan el Microsoft Office instalado. Lo demás no necesita nada más.
- **PDF a Word** no incluye comentarios ni sellos añadidos sobre la página.

## Desde la consola

`rustpdf.com`, en la carpeta del programa, hace trabajos sin abrir ventanas, por ejemplo en una tarea programada:

```bat
"C:\Program Files\RustPDF\rustpdf.com" ocr C:\escaneos --en=C:\listos
"C:\Program Files\RustPDF\rustpdf.com" ayuda
```

Admite `unir`, `comprimir`, `ocr`, `word`, `excel`, `powerpoint`, `texto`, `imagenes`, `dividir`, `pdf` y `validar`, con
archivos, carpetas o `*.pdf`. Devuelve 0 si todo salió bien, 1 si algo falló y 2 si la orden está mal escrita.

## Atajos

| Acción | Atajo |
|---|---|
| Abrir / guardar / guardar como / imprimir | Ctrl+O / Ctrl+S / Ctrl+Mayús+S / Ctrl+P |
| Deshacer / rehacer | Ctrl+Z / Ctrl+Y |
| Buscar (ignora mayúsculas y tildes) | Ctrl+F, F3, Mayús+F3 |
| Buscar en una carpeta | Ctrl+Mayús+F |
| Reemplazar texto | Ctrl+H |
| Copiar / seleccionar la página | Ctrl+C / Ctrl+A |
| Zoom | Ctrl+rueda, Ctrl++, Ctrl+- |
| Página completa / tamaño real / ajustar al ancho | Ctrl+0 / Ctrl+1 / Ctrl+2 |
| Página anterior / siguiente | Ctrl+RePág / Ctrl+AvPág |
| Pasar entre documentos / cerrar uno | Ctrl+Tab, Ctrl+Mayús+Tab / Ctrl+W |
| Recorrer los botones | F6, Tab, flechas; Intro para pulsar |
| Cancelar un trabajo | Esc |
| Presentar (página por pantalla) | F5 o Ctrl+L; flechas, clic, rueda o mando a distancia para avanzar; Esc para salir |
| Girar la vista / pantalla completa | Ctrl+R / F11 |

## Desarrollo

```sh
tests/probar.sh                                  # todas las pruebas, en unos segundos
cargo build --profile rapido                     # para ver cambios de la interfaz
vendor/ia/descargar.sh                          # una vez: trae el motor del asistente
WIX=<carpeta de WiX 3.14> instalador/crear.sh    # deja la entrega y el MSI en dist
python instalador/firmar.py                      # firma dist/actualizacion.txt; se publica junto al MSI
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
| `src/assistant.rs`, `languages.rs`, `download.rs` | Asistente local, idiomas del OCR, descargas con huella comprobada |
| `src/headings.rs`, `contents.rs`, `numbering.rs` | Títulos, tabla de contenido y revisión de folios |
| `src/sign.rs`, `emblem.rs` | Firmar con un certificado de Windows y su logo |
| `src/comments.rs`, `links.rs`, `measure.rs`, `voice.rs` | Comentarios, enlaces, medidas y voz |
| `src/translate.rs`, `relayout.rs`, `forms.rs` | Traducción, traducción que conserva el diseño, formularios a Excel |
| `src/seals.rs`, `threats.rs`, `i18n.rs` | Sellos, contenido peligroso, idioma de la interfaz (`recursos/idiomas.tsv`) |
| `vista/` | Vista previa del Explorador (DLL aparte) |
| `src/crypt.rs`, `stamps.rs`, `recovery.rs`, `log.rs` | Contraseñas, firmas guardadas, copias de recuperación, registro |
| `src/fields.rs`, `merge.rs` | Crear y detectar campos, documentos desde Excel |
| `src/timestamp.rs`, `trust.rs` | Sello de tiempo y confianza de los certificados |
| `src/console.rs`, `consola/` | Órdenes de consola y su lanzador |
| `src/access.rs` | Lectores de pantalla |
| `src/app/`, `ribbon.rs`, `gfx.rs`, `theme.rs` | Interfaz: estado, cinta, dibujo y temas |
| `src/main.rs` | Ventana, diálogos y teclado |

PDFium 162.0.8230 (sin JavaScript) procede de `bblanchon/pdfium-binaries`. Tesseract 5.5.6 se compila con
`vendor/ocr/compilar-tesseract.sh`. Las licencias se reúnen en `dist\licencias.txt`.

## Licencia

[MIT](LICENSE). Los componentes de terceros conservan las suyas, que se instalan en `licencias.txt`.
