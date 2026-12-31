//! Buscador de funciones: se escribe lo que se quiere hacer y lleva al botón que lo hace.

use super::*;
use crate::i18n::tr;
use crate::text::words;

/// Función encontrada, con la pestaña donde está su botón si está en una.
pub(super) type Function = (Option<Tab>, &'static Button);

/// Resultados que se muestran.
pub(super) const MAX_FUNCTIONS: usize = 5;

/// Otras formas de pedir lo mismo. Las del botón y su explicación ya se buscan.
const SYNONYMS: [(Cmd, &str); 54] = [
    (Cmd::Ocr, "ocr escaneado buscable copiar imagen texto reconocimiento"),
    (Cmd::Folio, "folios foliado foliacion numerar expediente"),
    (Cmd::CheckNumbers, "faltan paginas faltantes perdidas desordenadas invertidas folios numeracion"),
    (Cmd::NumberPages, "numero pagina numeracion romanos letras formato"),
    (Cmd::SignDigital, "dnie dni electronico token refirma certificado reniec firmar"),
    (Cmd::Handwriting, "escrito mano manuscrito cursiva transcribir historia clinica caligrafia"),
    (Cmd::FillFromExcel, "combinar correspondencia plantilla cartas constancias certificados masivo campos"),
    (Cmd::DetectFields, "formulario rellenable automatico lineas casillas"),
    (Cmd::Tool(Tool::Field), "formulario rellenable casilla lista crear"),
    (Cmd::FormData, "campos encuesta respuestas tabla reunir recopilar datos"),
    (Cmd::Tool(Tool::Snapshot), "captura pantalla recorte recortar imagen pedazo copiar"),
    (Cmd::Elements, "panel lateral objetos insertados lista capas"),
    (Cmd::About, "version licencia informacion programa autor"),
    (Cmd::TwoWindows, "dividir pantalla ventana lado comparar dos"),
    (Cmd::Reopens, "sesion anterior ultima recordar abiertos"),
    (Cmd::TimeStamp, "sello tiempo tsa cronologico fecha hora rfc"),
    (Cmd::Validate, "verificar validador comprobar indecopi reniec autentico informe firma"),
    (Cmd::SignMany, "lote masivo varias muchos firmar certificado"),
    (Cmd::SignDraw, "rubrica visto bueno firmar mano"),
    (Cmd::SignImage, "rubrica escaneada firmar quitar fondo transparente"),
    (Cmd::InsertImage, "foto logo quitar fondo transparente blanco pegar insertar"),
    (Cmd::Tool(Tool::TextBox), "letra fuente tipografia tamano negrita cursiva insertar"),
    (Cmd::Tool(Tool::EditObject), "arrastrar desplazar editar elemento insertado"),
    (Cmd::Seal, "sellar tampon recibido mesa partes visto bueno"),
    (Cmd::Compress, "reducir peso achicar tamano ligero correo megas"),
    (Cmd::Merge, "juntar combinar unir fusionar concatenar varios"),
    (Cmd::Split, "separar dividir partir hojas rangos"),
    (Cmd::ExtractPages, "sacar separar guardar paginas sueltas"),
    (Cmd::DeletePages, "borrar eliminar quitar hoja pagina"),
    (Cmd::RotatePages, "rotar voltear enderezar vuelta"),
    (Cmd::PageUp, "mover ordenar reordenar arrastrar"),
    (Cmd::PageDown, "mover ordenar reordenar arrastrar"),
    (Cmd::Protect, "permisos impedir evitar imprimir copiar clave cifrar encriptar bloquear password contrasena"),
    (Cmd::Unlock, "clave descifrar desbloquear password"),
    (Cmd::RedactApply, "tachar ocultar censurar anonimizar"),
    (Cmd::Tool(Tool::Redact), "tachar ocultar censurar anonimizar negro"),
    (Cmd::RedactPersonal, "anonimizar censurar ley datos"),
    (Cmd::HiddenData, "metadatos limpiar privacidad"),
    (Cmd::Translate, "ingles idioma traductor traduccion"),
    (Cmd::Assistant, "ia inteligencia artificial chat preguntar resumen resumir"),
    (Cmd::Slides, "diapositivas exponer proyector presentacion pantalla completa"),
    (Cmd::FullScreen, "pantalla completa leer"),
    (Cmd::Theme, "oscuro claro noche color tema"),
    (Cmd::ReadAloud, "voz escuchar audio narrar"),
    (Cmd::AutoBookmarks, "indice contenido tabla titulos marcadores automatico figuras puntos sumario"),
    (Cmd::AddBookmark, "favorito indice"),
    (Cmd::Archive, "pdfa archivo largo plazo conservacion"),
    (Cmd::Scan, "digitalizar escaner"),
    (Cmd::Band, "cabecera pie membrete"),
    (Cmd::Watermark, "borrador copia confidencial"),
    (Cmd::Dossier, "caratula juntar unir"),
    (Cmd::Tool(Tool::EditText), "corregir modificar escribir cambiar"),
    (Cmd::Tool(Tool::Paragraph), "corregir modificar escribir cambiar texto renglones"),
    (Cmd::Tool(Tool::Distance), "regla medir plano"),
];

/// Lo que se ofrece antes de escribir nada.
const SUGGESTED: [Cmd; MAX_FUNCTIONS] = [Cmd::Folio, Cmd::SignDigital, Cmd::Compress, Cmd::Ocr, Cmd::Merge];

/// Todas las funciones, una vez cada una, en su propia pestaña antes que en «Inicio».
fn all() -> Vec<Function> {
    let mut out: Vec<Function> = Vec::new();
    let buttons = ribbon::all().map(|(tab, b)| (Some(tab), b));
    for (tab, button) in buttons.chain([(None, &ribbon::THEME), (None, &ribbon::QUICK[0])]) {
        if !out.iter().any(|(_, b)| b.cmd == button.cmd) {
            out.push((tab, button));
        }
    }
    out
}

/// Cuánto se parece una palabra escrita a otra: 3 si empieza igual, 1 si comparten la raíz, como «foliar» y «folios».
fn likeness(typed: &str, word: &str) -> u32 {
    const ROOT: usize = 4;
    if word.starts_with(typed) {
        return 3;
    }
    let shared = typed.chars().zip(word.chars()).take_while(|(a, b)| a == b).count();
    u32::from(shared >= ROOT && shared + 3 >= typed.chars().count())
}

/// Busca por lo que se escribe, en español o en el idioma de la interfaz.
pub(super) fn find(query: &str) -> Vec<Function> {
    /// Palabras que no dicen qué se busca.
    const EMPTY: [&str; 26] = [
        "a", "al", "como", "con", "de", "del", "el", "en", "la", "las", "lo", "los", "mi", "para", "pdf", "por",
        "quiero", "se", "un", "una", "y", "hacer", "poner", "the", "to", "how",
    ];
    let all = all();
    let typed = words(query);
    let useful: Vec<String> = typed.iter().filter(|w| !EMPTY.contains(&w.as_str())).cloned().collect();
    let typed = if useful.is_empty() { typed } else { useful };
    if typed.is_empty() {
        return SUGGESTED.iter().filter_map(|s| all.iter().find(|(_, b)| b.cmd == *s).copied()).collect();
    }
    let score = |b: &Button| {
        let extra = SYNONYMS.iter().find(|s| s.0 == b.cmd).map_or("", |s| s.1);
        let both = |t: &str| words(&format!("{t} {}", tr(t)));
        let places = [(both(b.label), 4), (words(extra), 3), (both(b.hint), 1)];
        let best = |t: &String| {
            let each = places.iter().flat_map(|(words, weight)| words.iter().map(move |w| likeness(t, w) * weight));
            each.max().unwrap_or(0)
        };
        let points: Vec<u32> = typed.iter().map(best).collect();
        // Al menos la mitad de lo escrito tiene que decir algo de la función.
        let known = points.iter().filter(|p| **p > 0).count();
        if known * 2 >= points.len() { points.iter().sum() } else { 0 }
    };
    let mut found: Vec<(u32, Function)> = all.into_iter().map(|f| (score(f.1), f)).filter(|f| f.0 > 0).collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().take(MAX_FUNCTIONS).map(|f| f.1).collect()
}

/// Nombre visible: los botones sin letrero se conocen por su explicación.
pub(super) fn name(button: &Button) -> &'static str {
    if button.label.is_empty() { button.hint } else { button.label }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_people_ask_for() {
        let first = |q: &str| find(q).first().map(|(_, b)| b.cmd);
        for (query, cmd) in [
            ("foliar", Cmd::Folio),
            ("FOLIACIÓN", Cmd::Folio),
            ("quiero firmar con DNI electrónico", Cmd::SignDigital),
            ("firmar muchos", Cmd::SignMany),
            ("reducir peso", Cmd::Compress),
            ("juntar pdf", Cmd::Merge),
            ("unir pdf", Cmd::Merge),
            ("fusionar", Cmd::Merge),
            ("separar", Cmd::Split),
            ("dividir", Cmd::Split),
            ("quitar hojas", Cmd::DeletePages),
            ("eliminar páginas", Cmd::DeletePages),
            ("extraer", Cmd::ExtractPages),
            ("poner clave", Cmd::Protect),
            ("páginas faltantes", Cmd::CheckNumbers),
            ("tema oscuro", Cmd::Theme),
            ("traducir", Cmd::Translate),
            ("ocr", Cmd::Ocr),
        ] {
            assert_eq!(first(query), Some(cmd), "{query}");
        }
        assert!(find("xyzzy").is_empty());
        assert_eq!(find("").len(), MAX_FUNCTIONS);
        assert_eq!(find("la").len(), find("la").len().min(MAX_FUNCTIONS));
    }

    #[test]
    fn every_synonym_belongs_to_a_button() {
        let all = all();
        for (cmd, _) in SYNONYMS {
            assert!(all.iter().any(|(_, b)| b.cmd == cmd), "{cmd:?}");
        }
    }
}
