//! Órdenes, ratón, teclado, búsqueda y selección.

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Controls::EM_SETSEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SendMessageW};

use super::elements::Look;
use super::*;
use crate::assistant;
use crate::dossier::Bookmark;
use crate::fields;
use crate::gfx::contains;
use crate::languages::{self, LANGUAGES};
use crate::measure::Scale;
use crate::pdfium::{Drawn, LinkTarget, Markup};
use crate::text::unrotate_point;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// Cambia un ancho.
    Widen,
    Arrow,
    Hand,
    Text,
    Cross,
    Move,
    Resize {
        rising: bool,
    },
}

const LOCKED: &str = "Documento con firma digital: solo lectura. Puedes imprimirlo, convertirlo o añadir otra firma.";

fn is_down(key: u16) -> bool {
    // SAFETY: consulta sin punteros.
    unsafe { GetKeyState(key.into()) < 0 }
}

/// Puntos de un trazo cuya curva cambia al añadir otro.
const RECENT: usize = 4;

impl App {
    pub(super) fn can_run(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Undo => self.status.can_undo,
            Cmd::Redo => self.status.can_redo,
            Cmd::Save => self.is_ready() && !self.locked,
            Cmd::RedactApply | Cmd::RedactClear => self.is_ready() && !self.censor.is_empty(),
            Cmd::Unlock => self.is_ready() && (self.has_password || self.rights != Rights::ALL),
            _ if cmd.works_empty() => true,
            _ => self.is_ready() && !(self.locked && cmd.modifies()),
        }
    }

    /// Quien protegió el documento no permite hacerlo sin la contraseña de los permisos.
    fn is_forbidden(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Print => !self.rights.can_print(),
            Cmd::Tool(Tool::Snapshot)
            | Cmd::Copy
            | Cmd::ToOffice(_)
            | Cmd::ToText
            | Cmd::ToImages
            | Cmd::ExtractPages
            | Cmd::Split
            | Cmd::Translate
            | Cmd::Handwriting => !self.rights.can_copy(),
            Cmd::Protect => self.rights != Rights::ALL,
            _ => false,
        }
    }

    /// Qué no permite quien protegió el documento.
    pub(super) fn restriction(&self) -> Option<&'static str> {
        match (self.rights.can_print(), self.rights.can_copy()) {
            (false, false) => {
                Some("Documento protegido: no permite imprimir ni copiar. «Quitar contraseña» lo levanta")
            }
            (false, true) => Some("Documento protegido: no permite imprimir. «Quitar contraseña» lo levanta"),
            (true, false) => Some("Documento protegido: no permite copiar. «Quitar contraseña» lo levanta"),
            (true, true) => None,
        }
    }

    pub(super) fn is_enabled(&self, item: Item) -> bool {
        match item {
            Item::Ribbon(b) | Item::Small(b) | Item::Card(b) => self.can_run(b.cmd),
            _ => true,
        }
    }

    /// Botón que corresponde al estado actual.
    pub(super) fn is_active(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Tool(t) => self.is_ready() && self.again.unwrap_or(self.tool) == t,
            Cmd::SignDraw | Cmd::SignImage | Cmd::InsertImage => false,
            Cmd::Columns(n) => self.layout.columns() == n,
            Cmd::Tint(t) => self.tint == t,
            Cmd::ReadAloud => self.narration.is_some(),
            Cmd::AutoScroll => self.auto_scroll,
            Cmd::FitWidth => self.is_ready() && self.fit == Fit::Width,
            Cmd::FitPage => self.is_ready() && self.fit == Fit::Page,
            Cmd::Assistant => self.has_chat(),
            Cmd::Reopens => self.settings.borrow().reopens,
            Cmd::Elements => self.has_elements(),
            _ => false,
        }
    }

    pub fn command(&mut self, cmd: Cmd) -> Option<Action> {
        if self.modal.is_some() {
            if cmd == Cmd::Escape {
                return self.close_modal(false);
            }
            return None;
        }
        if !self.can_run(cmd) {
            if self.locked && cmd.modifies() {
                self.warn(LOCKED);
            }
            return None;
        }
        if self.is_forbidden(cmd) {
            self.warn(
                self.restriction().unwrap_or("Hace falta la contraseña de los permisos. Usa «Quitar contraseña»"),
            );
            return None;
        }
        if cmd != Cmd::Escape
            && let Some(action) = self.commit_inline()
        {
            return Some(action);
        }
        let (w, h) = self.view();
        let middle = (w / 2.0, h / 2.0);
        let export = |kind| Some(Action::Export(kind));
        match cmd {
            Cmd::Open => return Some(Action::OpenDialog),
            Cmd::Save => return Some(Action::Save),
            Cmd::SaveAs => return Some(Action::SaveAs),
            Cmd::Print if self.worker.is_printing() => self.warn("Ya hay una impresión en curso"),
            Cmd::Print => return Some(Action::PrintDialog),
            Cmd::Undo => {
                // Lo peligroso que se quitó vuelve con el deshacer: mejor avisar de más.
                if !self.disarmed.is_empty() {
                    self.threats = std::mem::take(&mut self.disarmed);
                    self.resize();
                }
                self.worker.change(Change::Undo);
            }
            Cmd::Redo => self.worker.change(Change::Redo),
            Cmd::Theme => {
                let mut settings = self.settings.borrow_mut();
                settings.is_dark = !settings.is_dark;
                self.theme = if settings.is_dark { DARK } else { LIGHT };
                settings.save();
            }
            Cmd::SidePanel => {
                let mut settings = self.settings.borrow_mut();
                settings.shows_side = !settings.shows_side;
                settings.save();
                drop(settings);
                self.resize();
            }
            Cmd::Tool(tool) => {
                self.set_tool(tool);
                self.form = None;
                match tool {
                    Tool::Markup(_) if self.selection.is_some() => self.mark_selection(),
                    Tool::Paragraph => {
                        self.tell("Haz clic en el párrafo que quieras cambiar. Intro aplica y Esc cancela")
                    }
                    Tool::EditText => self.tell("Haz clic en la línea que quieras cambiar. Intro aplica y Esc cancela"),
                    Tool::Redact => self.tell("Arrastra sobre lo que quieras tapar. Un clic en una marca la quita"),
                    Tool::Snapshot => self.tell("Arrastra sobre la zona que quieras copiar"),
                    Tool::Field => self.tell("Arrastra donde irá el campo. Un clic sobre uno lo quita"),
                    Tool::Link => {
                        self.tell("Arrastra sobre lo que será el enlace. Haz clic en uno para cambiarlo o quitarlo")
                    }
                    Tool::Distance | Tool::Area => {
                        let scale = self.scale_used();
                        let unit = crate::measure::UNITS[scale.unit].0;
                        let how = if tool == Tool::Distance {
                            "Arrastra de un punto a otro"
                        } else {
                            "Marca las esquinas y termina con doble clic o Intro"
                        };
                        self.tell(&format!("{how}. Escala 1:{}, en {unit}", scale.ratio));
                    }
                    Tool::Callout => self.tell("Arrastra desde lo que quieres señalar hasta donde irá el texto"),
                    _ => {}
                }
            }
            Cmd::SignDraw => self.open_signature(),
            Cmd::SignImage | Cmd::InsertImage => {
                return Some(Action::ChooseStamp { is_signature: cmd == Cmd::SignImage });
            }
            Cmd::Folio => self.open_form(FormKind::Folio),
            Cmd::Seal => self.open_form(FormKind::Seal),
            Cmd::Assistant => self.toggle_chat(),
            Cmd::Band => self.open_form(FormKind::Band),
            Cmd::Replace => self.open_form(FormKind::Replace),
            Cmd::Scale => self.open_form(FormKind::Scale),
            Cmd::ReadAloud => self.toggle_narration(),
            Cmd::Language => self.open_form(FormKind::Language),
            Cmd::Updates => self.ask_update(),
            Cmd::RedactHits => self.mark_hits(),
            Cmd::RedactPersonal => {
                self.progress = Some("Buscando datos personales…".into());
                self.worker.change(Change::FindPersonal);
            }
            Cmd::RedactClear => {
                self.censor.clear();
                self.place();
            }
            Cmd::RedactApply => return Some(Action::Redact),
            Cmd::ShowLog => return Some(Action::ShowLog),
            Cmd::CloseTab => return Some(Action::CloseTab(None)),
            Cmd::Elements => self.toggle_elements(),
            Cmd::About => self.open_form(FormKind::About),
            Cmd::TwoWindows if self.is_dirty() => self.warn("Guarda antes los cambios"),
            Cmd::TwoWindows => return Some(Action::TwoWindows),
            Cmd::Reopens => {
                let mut settings = self.settings.borrow_mut();
                settings.reopens = !settings.reopens;
                settings.save();
                let is_on = settings.reopens;
                drop(settings);
                self.tell(if is_on {
                    "Al empezar se abrirá lo que quedó abierto"
                } else {
                    "Al empezar ya no se abrirá lo anterior"
                });
            }
            Cmd::NextTab | Cmd::PrevTab => return Some(Action::NextTab { forward: cmd == Cmd::NextTab }),
            Cmd::Ocr if self.worker.is_busy() => self.warn("Espera a que termine el trabajo en curso"),
            Cmd::Ocr => {
                self.progress = Some("Preparando el reconocimiento de texto…".into());
                self.worker.ocr();
            }
            Cmd::Watermark => self.open_prompt(Prompt::Watermark, "Marca de agua", &crate::i18n::tr("BORRADOR")),
            Cmd::NumberPages => self.open_form(FormKind::Numbers),
            Cmd::Flatten => {
                let question = "Los comentarios y campos quedarán integrados en la página y ya no se podrán mover ni \
                                rellenar.\n\n¿Continuar?";
                return Some(Action::Confirm(question, Box::new(Edit::Flatten)));
            }
            Cmd::InsertBlank => self.worker.edit(Edit::InsertBlank { at: self.current_page() + 1 }),
            Cmd::InsertPdf => return Some(Action::InsertPdf),
            Cmd::DeletePages => {
                let pages = self.chosen_pages();
                self.marked.clear();
                self.worker.edit(Edit::DeletePages(pages));
            }
            Cmd::RotatePages => self.worker.edit(Edit::RotatePages(self.chosen_pages())),
            Cmd::PageUp | Cmd::PageDown => self.move_page(cmd == Cmd::PageDown),
            _ if self.worker.is_busy()
                && matches!(
                    cmd,
                    Cmd::ExtractPages
                        | Cmd::Split
                        | Cmd::ToOffice(_)
                        | Cmd::ToImages
                        | Cmd::ToText
                        | Cmd::Compress
                        | Cmd::CleanScan
                        | Cmd::Dossier
                        | Cmd::Resize
                        | Cmd::FindInFolder
                        | Cmd::Archive
                        | Cmd::Audit
                        | Cmd::Validate
                        | Cmd::SplitLot
                        | Cmd::Sheets
                        | Cmd::Repair
                        | Cmd::AddBookmark
                        | Cmd::RenameBookmark
                        | Cmd::RemoveBookmark
                        | Cmd::Properties
                        | Cmd::Attachments
                        | Cmd::HiddenData
                        | Cmd::Review
                        | Cmd::Comments
                        | Cmd::Translate
                        | Cmd::Handwriting
                        | Cmd::FormData
                        | Cmd::DetectFields
                        | Cmd::FillFromExcel
                        | Cmd::SignDigital
                        | Cmd::SignMany
                        | Cmd::AutoBookmarks
                        | Cmd::CheckNumbers
                        | Cmd::OcrLanguages
                        | Cmd::FromOffice(_)
                        | Cmd::FromImages
                        | Cmd::Merge
                        | Cmd::Scan
                        | Cmd::Batch
                        | Cmd::Compare
                        | Cmd::Protect
                        | Cmd::Unlock
                ) =>
            {
                self.warn("Espera a que termine el trabajo en curso");
            }
            Cmd::ExtractPages
            | Cmd::Split
            | Cmd::Resize
            | Cmd::SplitLot
            | Cmd::Compress
            | Cmd::Protect
            | Cmd::Unlock
            | Cmd::Compare
                if self.locked && !self.warned_copy =>
            {
                self.warned_copy = true;
                self.warn("La copia no conservará la firma digital. Pulsa otra vez para continuar");
            }
            Cmd::ExtractPages => return export(Export::Extract(self.chosen_pages())),
            Cmd::FindInFolder => return Some(Action::ChooseSearchFolder),
            Cmd::Watch => return Some(Action::ToggleWatch),
            Cmd::Archive => return Some(Action::Make(Make::Archive)),
            Cmd::Audit => {
                let name = self.path.as_ref().and_then(|p| p.file_name()).unwrap_or_default();
                return Some(Action::Make(Make::Audit(name.to_string_lossy().into_owned())));
            }
            Cmd::Resize => self.open_form(FormKind::Resize),
            Cmd::SplitLot => self.open_form(FormKind::SplitLot),
            Cmd::Sheets => self.open_form(FormKind::Sheets),
            Cmd::Repair => return Some(Action::Repair),
            Cmd::Dossier => return Some(Action::ChooseDossier),
            Cmd::Properties => self.worker.order(Order::Details(Ask::Properties)),
            Cmd::Attachments => self.worker.order(Order::Details(Ask::Attachments)),
            Cmd::Review => self.worker.order(Order::Review),
            Cmd::Comments => self.worker.order(Order::Comments),
            Cmd::Translate => self.ask_translation(),
            Cmd::Handwriting => self.open_form(FormKind::Handwriting { missing: assistant::reading_size() }),
            Cmd::FormData => return Some(Action::ChooseForms),
            Cmd::FillFromExcel => return Some(Action::ChooseBook),
            Cmd::DetectFields => self.worker.order(Order::Field(fields::Change::Detect)),
            Cmd::SignDigital if self.has_password || self.rights != Rights::ALL => {
                self.warn("Quita antes la contraseña con «Quitar contraseña»: cifrar el archivo rompería la firma");
            }
            Cmd::SignDigital => return Some(Action::ChooseCertificate),
            Cmd::SignMany => return Some(Action::ChooseToSign),
            Cmd::AutoBookmarks => self.open_form(FormKind::AutoBookmarks),
            Cmd::CheckNumbers => self.worker.order(Order::Numbering),
            Cmd::Functions => self.open_form(FormKind::Functions(Vec::new())),
            Cmd::OcrLanguages => {
                let missing = LANGUAGES.iter().map(|l| if languages::is_installed(l.code) { 0 } else { l.size });
                self.open_form(FormKind::OcrLanguages { missing: missing.collect() });
            }
            Cmd::HiddenData => self.worker.order(Order::Details(Ask::Hidden)),
            Cmd::AddBookmark => self.open_form(FormKind::AddBookmark { page: self.current_page() }),
            Cmd::RenameBookmark | Cmd::RemoveBookmark => match self.outline_at {
                Some(at) if cmd == Cmd::RenameBookmark => self.open_form(FormKind::RenameBookmark { at }),
                Some(at) => self.worker.order(Order::Bookmark(Bookmark::Remove { at })),
                None => {
                    self.side = Side::Outline;
                    self.warn("Elige primero un marcador en el panel «Índice»");
                }
            },
            Cmd::CleanScan => self.open_form(FormKind::Clean),
            Cmd::Scan => self.open_form(FormKind::Scan),
            Cmd::Batch => return Some(Action::ChooseBatch),
            Cmd::Compare => self.open_form(FormKind::Compare),
            Cmd::Protect => self.open_form(FormKind::Protect),
            Cmd::TimeStamp => self.open_form(FormKind::TimeStamp),
            Cmd::Validate if self.locked && self.raw_signatures.is_empty() => {
                self.tell("Un momento: se están comprobando las firmas");
            }
            Cmd::Validate if !self.locked => self.tell("Este documento no tiene firmas digitales"),
            Cmd::Validate => {
                let name = self.path.as_ref().and_then(|p| p.file_name()).unwrap_or_default();
                let name = name.to_string_lossy().into_owned();
                return Some(Action::Make(Make::Validation(name, self.raw_signatures.clone())));
            }
            Cmd::Unlock if self.rights != Rights::ALL => {
                if self.status.dirty {
                    self.warn("Guarda antes los cambios");
                } else {
                    self.open_form(FormKind::Permissions);
                }
            }
            Cmd::Unlock => return export(Export::Unlock),
            Cmd::Split => self.open_form(FormKind::Split),
            Cmd::ToOffice(Kind::Word) => return export(Export::Word),
            Cmd::ToOffice(Kind::Excel) => return export(Export::Excel),
            Cmd::ToOffice(Kind::PowerPoint) => return export(Export::PowerPoint),
            Cmd::ToImages => return export(Export::Images),
            Cmd::ToText => return export(Export::Text),
            Cmd::Compress => {
                self.open_form(FormKind::Compress { sizes: None });
                self.worker.order(Order::Estimate);
            }
            Cmd::FromOffice(kind) => return Some(Action::FromOffice(kind)),
            Cmd::FromImages => return Some(Action::FromImages),
            Cmd::Merge => return Some(Action::Merge),
            Cmd::PrevPage => self.go_to(self.current_page().saturating_sub(self.layout.columns())),
            Cmd::NextPage => self.go_to(self.current_page() + self.layout.columns()),
            Cmd::ZoomIn => self.zoom_by(ZOOM_STEP, middle),
            Cmd::ZoomOut => self.zoom_by(1.0 / ZOOM_STEP, middle),
            Cmd::ActualSize => self.zoom_by(1.0 / self.layout.zoom(), middle),
            Cmd::FitWidth => self.set_fit(Fit::Width),
            Cmd::FitPage => self.set_fit(Fit::Page),
            Cmd::RotateView => {
                let page = self.current_page();
                self.layout.rotate();
                self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, self.margin()));
            }
            Cmd::Columns(n) => {
                let page = self.current_page();
                self.layout.set_columns(n);
                self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, self.margin()));
            }
            Cmd::Tint(tint) => {
                self.tint = tint;
                self.stale(None);
                self.request();
            }
            Cmd::AutoScroll => self.set_auto_scroll(!self.auto_scroll),
            Cmd::FullScreen => return Some(Action::FullScreen),
            Cmd::Slides => return Some(Action::Slides),
            Cmd::Find if !self.full_screen => {
                // SAFETY: control hijo vivo; -1 selecciona todo el texto.
                unsafe {
                    SetFocus(self.controls.search);
                    SendMessageW(self.controls.search, EM_SETSEL, 0, -1);
                }
            }
            Cmd::Find => {}
            Cmd::NextHit => self.step_hit(true),
            Cmd::PrevHit => self.step_hit(false),
            Cmd::Copy => return self.selected_text().map(Action::Copy),
            Cmd::SelectPage => {
                let page = self.current_page();
                let count = self.pages.get(&page).map_or(0, |p| p.text.chars.len());
                self.selection = (count > 0).then(|| ((page, 0), (page, count - 1)));
            }
            Cmd::Delete => {
                if let Some((page, target, _)) = self.picked.take_if(|_| !self.is_awaiting) {
                    self.worker.edit(Edit::Delete { page, target });
                }
            }
            Cmd::Escape => return self.escape(),
        }
        self.redraw();
        None
    }

    /// Cancela lo más reciente, de una cosa en una.
    fn escape(&mut self) -> Option<Action> {
        if matches!(self.drag, Drag::Pages { .. }) {
            self.drag = Drag::None;
        } else if self.dropped.take().is_some() {
            // Lo que se escribe sigue como estaba.
        } else if self.inline.is_some() {
            self.close_inline();
            self.focus_document();
        } else if self.focused.take().is_some() {
            self.focus_document();
        } else if self.auto_scroll {
            self.set_auto_scroll(false);
        } else if self.toast.take().is_some() {
            self.place();
        } else if self.picked.is_some() && self.again.is_some() {
            self.accept();
        } else if self.outline_drawn.take().is_some()
            || self.stop_narration()
            || self.picked.take().is_some()
            || self.selection.take().is_some()
        {
        } else if self.chat.is_asking {
            self.worker.cancel();
            self.progress = Some("Cancelando…".into());
        } else if !matches!(self.tool, Tool::Select | Tool::Hand) {
            self.set_tool(Tool::Select);
        } else if self.worker.is_busy() {
            self.worker.cancel();
            self.progress = Some("Cancelando…".into());
        } else if self.full_screen {
            return Some(Action::FullScreen);
        } else {
            self.marked.clear();
            self.notice = None;
            if self.is_ready() {
                self.put(self.controls.search, "");
                self.search_changed();
            }
            self.focus_document();
        }
        self.redraw();
        None
    }

    fn move_page(&mut self, down: bool) {
        let from = self.chosen_pages()[0];
        let to = if down { from + 1 } else { from.wrapping_sub(1) };
        if to >= self.layout.len() {
            return;
        }
        self.worker.edit(Edit::MovePages { pages: vec![from], to });
        if !self.marked.is_empty() {
            self.marked = BTreeSet::from([to]);
        }
        self.go_to(to);
    }

    // ---- Teclado ----

    /// Teclas durante una presentación; las que no sirven se ignoran para no cambiar nada sin querer.
    pub fn slide_key(&mut self, key: u16) -> Option<Action> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_F5, VK_F11, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN,
            VK_RIGHT, VK_SPACE, VK_UP,
        };
        match key {
            VK_RIGHT | VK_DOWN | VK_NEXT | VK_RETURN => self.step_slide(true),
            VK_LEFT | VK_UP | VK_PRIOR | VK_BACK => self.step_slide(false),
            VK_SPACE => self.step_slide(!is_down(VK_SHIFT)),
            VK_HOME => self.go_to(0),
            VK_END => self.go_to(usize::MAX),
            VK_ESCAPE | VK_F5 | VK_F11 => return Some(Action::Slides),
            _ => {}
        }
        None
    }

    /// Teclas de desplazamiento y de formularios. Devuelve `true` si se usó.
    pub fn key(&mut self, key: u16) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
        };
        if let Some(page) = self.form {
            if matches!(key, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_DELETE) {
                self.worker.change(Change::FormKey { page, key });
                return true;
            }
            // Las letras y el espacio llegan como caracteres.
            return false;
        }
        let line = self.line();
        match key {
            VK_UP => self.scroll_by(0.0, -line),
            VK_DOWN => self.scroll_by(0.0, line),
            VK_LEFT => self.scroll_by(-line, 0.0),
            VK_RIGHT => self.scroll_by(line, 0.0),
            VK_PRIOR => self.scroll_page(-1.0),
            VK_NEXT => self.scroll_page(1.0),
            VK_SPACE => self.scroll_page(if is_down(VK_SHIFT) { -1.0 } else { 1.0 }),
            VK_HOME => self.scroll_ends(false),
            VK_END => self.scroll_ends(true),
            VK_RETURN if self.outline_drawn.is_some() || self.picked.is_some() => {
                self.accept();
            }
            _ => return false,
        }
        true
    }

    /// Carácter para el campo de formulario activo.
    pub fn character(&mut self, c: u32) {
        /// Los controles que no son retroceso, tabulador ni Intro son atajos.
        const ALLOWED: [u32; 3] = [8, 9, 13];
        if let Some(page) = self.form
            && (c >= 32 || ALLOWED.contains(&c))
        {
            self.worker.change(Change::FormChar { page, c });
        }
    }

    /// Indica si el campo de texto compartido acepta varias líneas.
    pub fn input_is_multiline(&self) -> bool {
        match (&self.modal, &self.inline) {
            (Some(Modal::Text { purpose, .. }), _) => *purpose != Prompt::Watermark,
            (Some(_), _) => false,
            (_, Some(i)) => !matches!(i.kind, InlineKind::Line(..)),
            _ => false,
        }
    }

    /// Hay un campo de formulario del PDF recibiendo el teclado.
    pub fn is_filling(&self) -> bool {
        self.form.is_some()
    }

    pub fn has_modal(&self) -> bool {
        self.modal.is_some()
    }

    /// Va a la página escrita en la barra.
    pub fn submit_page(&mut self) {
        if let Ok(n) = get_text(self.controls.page).trim().parse::<usize>() {
            self.go_to(n.saturating_sub(1));
        }
        self.shown_page = usize::MAX;
        self.after_scroll();
        self.focus_document();
    }

    // ---- Búsqueda ----

    pub fn search_changed(&mut self) {
        if !self.is_ready() {
            return;
        }
        let query = get_text(self.controls.search);
        self.hits = Hits { searching: !query.trim().is_empty(), ..Hits::default() };
        self.worker.search(&query, self.current_page());
        self.redraw();
    }

    /// Busca un texto ahora o, si el documento aún se está abriendo, cuando termine.
    pub fn search_when_ready(&mut self, query: String) {
        if self.is_ready() {
            self.put(self.controls.search, &query);
            self.search_changed();
        } else {
            self.pending_search = Some(query);
        }
    }

    fn step_hit(&mut self, forward: bool) {
        let all = || self.hits.pages.iter().flat_map(|(&p, h)| (0..h.len()).map(move |i| (p, i)));
        let Some(current) = self.hits.current else { return };
        let next = if forward {
            all().find(|&h| h > current).or_else(|| all().next())
        } else {
            all().take_while(|&h| h < current).last().or_else(|| all().last())
        };
        if let Some(hit) = next {
            self.show_hit(hit);
        }
    }

    pub(super) fn show_hit(&mut self, hit: (usize, usize)) {
        self.hits.current = Some(hit);
        let rect = self.hits.pages.get(&hit.0).and_then(|h| h.get(hit.1)).and_then(|r| r.first()).copied();
        if let Some(rect) = rect {
            self.reveal(hit.0, rect);
        }
    }

    pub(super) fn hits_text(&self) -> String {
        match self.hits.current {
            Some((page, i)) => {
                let before: usize = self.hits.pages.range(..page).map(|(_, h)| h.len()).sum();
                format!("{}/{}", before + i + 1, self.hits.total)
            }
            None if self.hits.searching => "…".into(),
            None if get_text(self.controls.search).trim().is_empty() => String::new(),
            None => "Sin datos".into(),
        }
    }

    // ---- Ratón ----

    /// Convierte un punto de la ventana en página y coordenadas 0..1 sin rotar.
    fn page_point(&self, x: i32, y: i32) -> Option<(usize, Point)> {
        if !self.is_ready() {
            return None;
        }
        let a = self.area();
        let at = self.layout.anchor_at(self.scroll.0 + f64::from(x - a.left), self.scroll.1 + f64::from(y - a.top))?;
        Some((at.page, unrotate_point(at.fx as f32, at.fy as f32, self.layout.rotation())))
    }

    /// Como `page_point`, pero solo si el punto cae dentro de la página.
    fn on_page(&self, x: i32, y: i32) -> Option<(usize, Point)> {
        self.page_point(x, y).filter(|(_, (fx, fy))| (0.0..=1.0).contains(fx) && (0.0..=1.0).contains(fy))
    }

    /// Punto de una página concreta, aunque el ratón se haya salido de ella.
    fn point_in(&self, page: usize, x: i32, y: i32) -> Point {
        let Some(r) = self.layout.rect(page).map(|r| self.on_screen(r)) else { return (0.0, 0.0) };
        let clamp = |v: f64| v.clamp(0.0, 1.0) as f32;
        unrotate_point(clamp((f64::from(x) - r.x) / r.w), clamp((f64::from(y) - r.y) / r.h), self.layout.rotation())
    }

    fn link_at(&self, x: i32, y: i32) -> Option<&LinkTarget> {
        let (page, (fx, fy)) = self.page_point(x, y)?;
        self.pages.get(&page)?.links.iter().find(|l| l.rect.contains(fx, fy)).map(|l| &l.target)
    }

    pub(super) fn note_at(&self, x: i32, y: i32) -> Option<(usize, &AnnotInfo)> {
        let (page, (fx, fy)) = self.on_page(x, y)?;
        let note = self.pages.get(&page)?.annots.iter().rev().find(|a| a.is_note && a.rect.contains(fx, fy))?;
        Some((page, note))
    }

    /// Lo elegido se puede arrastrar: los resaltados siguen a su texto.
    pub(super) fn can_move_picked(&self) -> bool {
        self.picked_info().is_none_or(|i| i.movable)
    }

    fn item_at(&self, x: i32, y: i32) -> Option<Item> {
        if let Some(hot) = self.bar().and_then(|b| b.hots.into_iter().find(|h| contains(&h.rect, x, y))) {
            return Some(hot.item);
        }
        // Con un cuadro abierto lo demás no responde.
        let modal = self.modal.is_some();
        self.hots.iter().rev().find(|h| contains(&h.rect, x, y) && (!modal || h.item.is_modal())).map(|h| h.item)
    }

    fn text_position(&self, x: i32, y: i32) -> Option<TextPos> {
        let (page, (fx, fy)) = self.page_point(x, y)?;
        self.pages.get(&page)?.text.nearest(fx, fy).map(|i| (page, i))
    }

    pub(super) fn click_item(&mut self, item: Item) -> Option<Action> {
        match item {
            Item::Ribbon(b) | Item::Small(b) | Item::Card(b) => return self.command(b.cmd),
            Item::OpenBig => return Some(Action::OpenDialog),
            Item::Tab(tab) => {
                self.tab = tab;
                self.place();
            }
            Item::MoreTabs => {
                let hot = self.hots.iter().find(|h| h.item == item)?;
                return Some(Action::PickTab(zone(hot.rect)));
            }
            Item::Color(c) => {
                self.dropped = None;
                if self.uses_highlight() {
                    self.highlight = c;
                } else {
                    self.set_look(Look::Color(c));
                }
            }
            Item::Width(w) => self.set_look(Look::Width(w)),
            Item::Bold => self.set_look(Look::Bold),
            Item::Italic => self.set_look(Look::Italic),
            Item::Underline => self.set_look(Look::Underline),
            Item::Strike => self.set_look(Look::Strike),
            Item::Above(is_above) => self.set_look(Look::Above(is_above)),
            Item::Font | Item::Size => {
                let hot = self.all_hots().into_iter().rev().find(|h| h.item == item && self.is_near(h.rect))?;
                let r = zone(hot.rect);
                self.hover = None;
                self.redraw();
                return Some(if item == Item::Font { Action::PickFont(r) } else { Action::PickSize(r) });
            }
            Item::EditPicked => match (self.picked, self.picked_info().cloned()) {
                (Some((page, ..)), Some(info)) => self.edit_element(page, info),
                _ => self.open_picked_line(),
            },
            Item::DeletePicked => return self.command(Cmd::Delete),
            Item::Drop(_)
            | Item::Dash(_)
            | Item::Fill(_)
            | Item::Opacity(_)
            | Item::Ends(_)
            | Item::Unit(_)
            | Item::Ratio(_)
            | Item::Flush(_)
            | Item::Spacing(_)
            | Item::List(_)
            | Item::Case(_)
            | Item::MoreScales
            | Item::Accept
            | Item::CornerBack => return self.click_bar(item),
            Item::ElementsClose => self.toggle_elements(),
            Item::Element(_) | Item::ElementEdit(_) | Item::ElementDelete(_) => self.click_element(item),
            Item::Side(side) => {
                self.side = side;
                self.scroll_side(0);
            }
            Item::Recent(i) => return self.settings.borrow().recent.get(i).map(|r| Action::OpenPath(r.path.clone())),
            Item::Reopen => return Some(Action::Reopen),
            Item::Banner => {
                self.settings.borrow_mut().shows_side = true;
                self.side = Side::Signatures;
                self.side_scroll = 0;
                self.resize();
            }
            Item::Doc(i) => return Some(Action::Activate(i)),
            Item::DocClose(i) => return Some(Action::CloseTab(Some(i))),
            Item::ModalKeep => {
                if let Some(Modal::Signature { keep, .. }) = &mut self.modal {
                    *keep = !*keep;
                }
            }
            Item::Field(i) => self.activate_field(i),
            Item::Choice(row, option) => {
                self.choose(row, option);
                // En el buscador de funciones, elegir ya es usarla.
                if matches!(&self.modal, Some(Modal::Form(f)) if f.is_finder()) {
                    return self.close_modal(true);
                }
            }
            Item::Danger if self.worker.is_busy() => self.warn("Espera a que termine el trabajo en curso"),
            // Se revisa otra vez: el documento pudo cambiar desde que se abrió.
            Item::Danger => self.worker.order(Order::Review),
            Item::DangerClose => {
                self.threats.clear();
                self.resize();
            }
            Item::Update => self.download_update(),
            Item::UpdateNotes => return update::found().map(|r| Action::Browse(r.page())),
            Item::UpdateClose => {
                update::hide();
                self.resize();
            }
            Item::Saved(i) => {
                if let Some(Modal::Signature { saved, .. }) = self.modal.take()
                    && let Some((s, _)) = saved.into_iter().nth(i)
                {
                    self.set_stamp(s.stamp);
                }
                self.focused = None;
                self.place();
            }
            Item::Forget(i) => {
                if let Some(Modal::Signature { saved, .. }) = &mut self.modal
                    && i < saved.len()
                {
                    saved.remove(i).0.remove();
                }
                self.focused = None;
                self.place();
            }
            Item::ModalOk | Item::ModalCancel | Item::ModalClose => return self.close_modal(item == Item::ModalOk),
            Item::ModalClear => {
                if let Some(Modal::Signature { strokes, .. }) = &mut self.modal {
                    strokes.clear();
                }
            }
            Item::ToastOpen | Item::ToastShow | Item::ToastClose => {
                let path = self.toast.take().map(|t| t.path);
                self.place();
                self.redraw();
                return match item {
                    Item::ToastOpen => path.map(Action::Launch),
                    Item::ToastShow => path.map(Action::Reveal),
                    _ => None,
                };
            }
            item => return self.click_chat(item),
        }
        self.redraw();
        None
    }

    /// Las notas y el resaltado tienen su propio color: suele ser claro.
    pub(super) fn uses_highlight(&self) -> bool {
        let has_target = self.inline.is_some() || self.picked.is_some();
        self.tab == Tab::Comment
            && !has_target
            && matches!(self.tool, Tool::Select | Tool::Note | Tool::Markup(Markup::Highlight))
    }

    pub fn mouse_down(&mut self, x: i32, y: i32) -> Option<Action> {
        self.focused = None;
        if self.is_presenting() && self.modal.is_none() {
            self.step_slide(true);
            return None;
        }
        // Pulsar fuera de un desplegable solo lo cierra.
        if self.dropped.is_some() && !self.is_on_bar(x, y) {
            self.dropped = None;
            self.redraw();
            return None;
        }
        if let Some(item) = self.item_at(x, y) {
            return if self.is_enabled(item) || self.locked { self.click_item(item) } else { None };
        }
        if self.modal.is_some() {
            let pad = self.pad();
            if let Some(Modal::Signature { strokes, .. }) = &mut self.modal
                && contains(&pad, x, y)
            {
                strokes.push(vec![pad_point(pad, x, y)]);
                self.drag = Drag::Signature;
            }
            return None;
        }
        if self.is_on_bar(x, y) {
            return None;
        }
        if self.inline_edge().is_some_and(|r| contains(&r, x, y)) {
            self.drag = Drag::Edge;
            return None;
        }
        if self.inline.is_some() {
            return self.commit_inline();
        }
        let area = self.area();
        if self.has_side() && contains(&self.side_area(), x, y) {
            self.click_side(y);
            return None;
        }
        if !contains(&area, x, y) {
            return None;
        }
        if let Some((track, thumb)) = self.scroll_bar()
            && contains(&track, x, y)
        {
            let offset = if contains(&thumb, x, y) {
                f64::from(y - thumb.top)
            } else {
                f64::from(thumb.bottom - thumb.top) / 2.0
            };
            self.drag = Drag::ScrollBar { offset };
            self.mouse_move(x, y);
            return None;
        }
        self.focus_document();
        self.selection = None;
        self.redraw();
        self.tool_down(x, y)
    }

    fn tool_down(&mut self, x: i32, y: i32) -> Option<Action> {
        // Lo recién dibujado se da por bueno al empezar otra cosa con la misma herramienta.
        if let Some(tool) = self.again.filter(|_| self.picked_grip(x, y).is_none()) {
            self.set_tool(tool);
        }
        if matches!(self.tool, Tool::Hand | Tool::Select) {
            match self.link_at(x, y).cloned() {
                Some(LinkTarget::Page(page)) => {
                    self.go_to(page);
                    return None;
                }
                Some(LinkTarget::Uri(uri)) => return Some(Action::Browse(uri)),
                None => {}
            }
        }
        let (page, at) = match self.on_page(x, y) {
            Some(found) => found,
            None if self.tool == Tool::Hand => (0, (0.0, 0.0)),
            None => {
                self.picked = None;
                self.form = None;
                return None;
            }
        };
        if matches!(self.tool, Tool::Select | Tool::EditObject) && !self.is_awaiting {
            if let Some((p, target, rect)) = self.picked
                && let Some(grip) = self.picked_grip(x, y)
            {
                let from = self.point_in(p, x, y);
                self.drag = Drag::Object { page: p, target, original: rect, grip, from, rect };
                return None;
            }
            self.picked = None;
            if let Some(info) = self.element_at(page, at, self.tool == Tool::Select).cloned() {
                self.form = None;
                self.grab_element(page, at, info);
                return None;
            }
        }
        match self.tool {
            Tool::Hand => self.drag = Drag::Pan { from: (x, y), scroll: self.scroll },
            Tool::Select | Tool::Markup(_) => {
                if self.tool == Tool::Select && !self.locked {
                    // Si resulta ser un campo de formulario, recibirá el teclado.
                    self.form = Some(page);
                    self.worker.change(Change::FormClick { page, at });
                }
                self.drag = Drag::Text;
                // Queda pendiente hasta que el ratón se mueva: un clic simple no selecciona.
                self.selection = self.text_position(x, y).map(|p| (p, p));
            }
            Tool::Note => self.open_prompt(Prompt::Note { page, at }, "Nota nueva", ""),
            Tool::TextBox => match self.element_at(page, at, true).filter(|a| a.typed.is_some()).cloned() {
                // Sobre un texto ya escrito se cambia ese, en vez de poner otro encima.
                Some(info) => self.edit_element(page, info),
                None => self.start_inline(page, at, self.text_size, InlineKind::New { arrow_to: None }, ""),
            },
            Tool::Pen => self.drag = Drag::Stroke { page, points: vec![at] },
            Tool::Link => {
                let links = self.pages.get(&page).map(|p| p.links.as_slice()).unwrap_or_default();
                match links.iter().rev().find(|l| l.rect.contains(at.0, at.1)).cloned() {
                    Some(link) => self.ask_link(page, link.rect, Some(link.target)),
                    None => self.drag = Drag::Shape { page, from: at, to: at },
                }
            }
            Tool::Area => match &mut self.outline_drawn {
                Some((p, points, to)) if *p == page => {
                    *to = at;
                    if points.last() != Some(&at) {
                        points.push(at);
                    }
                }
                _ => self.outline_drawn = Some((page, vec![at], at)),
            },
            Tool::Snapshot
            | Tool::Field
            | Tool::Rectangle
            | Tool::Ellipse
            | Tool::Line
            | Tool::Arrow
            | Tool::Callout
            | Tool::Distance => {
                self.drag = Drag::Shape { page, from: at, to: at };
            }
            Tool::Redact => {
                if let Some(i) = self.censor.iter().position(|m| m.0 == page && m.1.contains(at.0, at.1)) {
                    self.censor.remove(i);
                    self.place();
                } else {
                    self.drag = Drag::Shape { page, from: at, to: at };
                }
            }
            Tool::Eraser => self.worker.change(Change::Erase { page, at }),
            // Hasta conocer el resultado del cambio anterior, el texto en pantalla puede ser el viejo.
            Tool::EditText | Tool::Paragraph if self.worker.has_pending() => {
                self.warn("Un momento: se está aplicando el cambio anterior")
            }
            Tool::EditText | Tool::Paragraph => {
                if let Some((page, index)) = self.text_position(x, y) {
                    let is_line = self.tool == Tool::EditText;
                    let whole = Change::Paragraph { page, index, at };
                    self.worker.change(if is_line { Change::Line { page, index } } else { whole });
                } else {
                    self.warn("Aquí no hay texto. Si es un escaneo, usa «Reconocer texto» o agrega texto encima");
                }
            }
            Tool::EditObject => {
                self.is_awaiting = true;
                self.worker.change(Change::Pick { page, at });
            }
            Tool::Place => self.place_stamp(page, at),
        }
        None
    }

    fn place_stamp(&mut self, page: usize, at: Point) {
        /// Ancho inicial respecto a la página.
        const WIDTH: f32 = 0.28;
        if let Some((draft, everywhere)) = self.seal.take() {
            let pages = if everywhere { (0..self.layout.len()).collect() } else { vec![page] };
            self.worker.edit(Edit::Seal { pages, at, seal: draft.seal() });
            // El siguiente sello lleva el número que sigue.
            let number = crate::seals::next_number(&draft.number);
            self.settings.borrow_mut().seal = Some(Draft { number, ..draft });
            self.settings.borrow().save();
            self.set_tool(if everywhere { Tool::Select } else { Tool::EditObject });
            if !everywhere {
                self.select(page, None);
                self.tell("Arrástrala para moverla o usa las esquinas para cambiar el tamaño");
            }
            return;
        }
        let Some(stamp) = self.stamp.take() else { return };
        let aspect = match &stamp {
            Stamp::Image(i) => i.size().0 as f32 / i.size().1.max(1) as f32,
            Stamp::Ink(_, aspect) => *aspect,
        };
        // El alto no pasa de un tercio de la página.
        let h = (WIDTH * self.aspect(page) / aspect).min(0.33);
        let w = h * aspect / self.aspect(page);
        let (x0, y0) = ((at.0 - w / 2.0).clamp(0.0, 1.0 - w), (at.1 - h / 2.0).clamp(0.0, 1.0 - h));
        let rect = Rect { x0, y0, x1: x0 + w, y1: y0 + h };
        self.worker.edit(match stamp {
            Stamp::Image(image) => Edit::Image { page, rect, image },
            Stamp::Ink(strokes, _) => {
                let place = |p: &Point| (x0 + p.0 * w, y0 + p.1 * h);
                let strokes = strokes.iter().map(|s| s.iter().map(place).collect()).collect();
                Edit::Ink { page, strokes, drawn: Drawn::plain(SIGNATURE_INK, 1.6) }
            }
        });
        // Queda seleccionada para ajustarla.
        self.set_tool(Tool::EditObject);
        self.select(page, None);
        self.tell("Arrástrala para moverla o usa las esquinas para cambiar el tamaño");
    }

    fn grip_at(&self, page: usize, r: Rect, x: i32, y: i32) -> Option<Grip> {
        let s = self.rect_on_screen(page, r)?;
        let near = self.px(8);
        if self.layout.rotation() == 0 {
            for (right, bottom) in [(true, true), (false, true), (true, false), (false, false)] {
                let (cx, cy) = (if right { s.right } else { s.left }, if bottom { s.bottom } else { s.top });
                if (x - cx).abs() <= near && (y - cy).abs() <= near {
                    return Some(Grip::Corner(right, bottom));
                }
            }
        }
        contains(&s, x, y).then_some(Grip::Body)
    }

    fn click_side(&mut self, y: i32) {
        let y = y - self.side_area().top + self.side_scroll;
        match self.side {
            Side::Thumbs => {
                let page = self.thumb_tops().partition_point(|&t| t <= y).saturating_sub(1);
                if page >= self.layout.len() {
                    return;
                }
                if is_down(VK_SHIFT) {
                    let (a, b) = (page.min(self.mark_anchor), page.max(self.mark_anchor));
                    self.marked = (a..=b).collect();
                } else if is_down(VK_CONTROL) {
                    if !self.marked.remove(&page) {
                        self.marked.insert(page);
                    }
                    self.mark_anchor = page;
                } else {
                    // La lista puede desplazarse para mostrar la página: cuenta dónde se pulsó.
                    let from = y - self.side_scroll;
                    // Varias marcadas se arrastran juntas: solo al soltar sin moverlas queda la elegida.
                    if !self.marked.contains(&page) {
                        self.marked = BTreeSet::from([page]);
                    }
                    self.mark_anchor = page;
                    self.go_to(page);
                    let pages = self.marked.iter().copied().collect();
                    self.drag = Drag::Pages { pages, from, before: None };
                }
            }
            Side::Outline => {
                let row = (y - self.px(6)) / self.px(28).max(1);
                self.outline_at = usize::try_from(row).ok().filter(|&i| i < self.outline.len());
                if let Some((_, _, Some(page))) = self.outline_at.and_then(|i| self.outline.get(i)) {
                    self.go_to(*page);
                }
            }
            Side::Signatures => {}
        }
        self.redraw();
    }

    pub fn double_click(&mut self, x: i32, y: i32) -> Option<Action> {
        if let (Some(Item::Element(i)), false) = (self.item_at(x, y), self.is_presenting()) {
            self.click_element(Item::ElementEdit(i));
            return None;
        }
        if self.is_presenting() || self.item_at(x, y).is_some() || self.modal.is_some() || !contains(&self.area(), x, y)
        {
            return self.mouse_down(x, y);
        }
        let note = self.note_at(x, y).map(|(page, n)| (page, n.index, n.contents.clone()));
        if let Some((page, annot, text)) = note.filter(|_| !self.locked) {
            self.drag = Drag::None;
            self.open_prompt(Prompt::EditNote { page, annot }, "Editar nota", &text);
            return None;
        }
        if self.tool == Tool::Area && self.outline_drawn.is_some() {
            self.finish_area();
            return None;
        }
        let is_choosing = matches!(self.tool, Tool::Select | Tool::EditObject);
        if let Some((page, at)) = self.on_page(x, y).filter(|_| is_choosing && self.inline.is_none())
            && let Some(info) = self.element_at(page, at, self.tool == Tool::Select).cloned()
        {
            self.edit_element(page, info);
            return None;
        }
        // Lo que hay debajo no es algo insertado: si es texto del documento, también se edita.
        if let Some((page, at)) = self.on_page(x, y).filter(|_| self.tool == Tool::EditObject && self.inline.is_none())
            && self.open_line(page, at)
        {
            return None;
        }
        if !matches!(self.tool, Tool::Select | Tool::Markup(_)) {
            return self.mouse_down(x, y);
        }
        if let Some((page, i)) = self.text_position(x, y)
            && let Some(info) = self.pages.get(&page)
        {
            let (a, b) = info.text.word_at(i);
            self.selection = Some(((page, a), (page, b)));
            self.drag = Drag::None;
            if matches!(self.tool, Tool::Markup(_)) {
                self.mark_selection();
            }
            self.redraw();
        }
        None
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) {
        if self.is_presenting() && self.modal.is_none() {
            self.wake_pointer();
            return;
        }
        let area = self.area();
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None => {
                if let Some(page) = self.outline_drawn.as_ref().map(|o| o.0) {
                    let to = self.point_in(page, x, y);
                    if let Some(drawn) = &mut self.outline_drawn {
                        drawn.2 = to;
                    }
                    self.redraw();
                }
                let hover = self.item_at(x, y);
                let note = if hover.is_none() && self.modal.is_none() { self.note_at(x, y) } else { None };
                let note = note.filter(|(_, n)| !n.contents.is_empty()).map(|(_, n)| n.contents.clone());
                let changed = self.hover_note.as_ref().map(|n| &n.0) != note.as_ref();
                if changed {
                    self.hover_note = note.map(|text| (text, (x, y)));
                }
                if changed || hover != self.hover {
                    self.hover = hover;
                    self.redraw();
                }
                return;
            }
            Drag::Text => {
                if y < area.top {
                    self.scroll_by(0.0, -self.line());
                } else if y > area.bottom {
                    self.scroll_by(0.0, self.line());
                }
                if let Some(end) = self.text_position(x, y.clamp(area.top, area.bottom)) {
                    self.selection = Some((self.selection.map_or(end, |s| s.0), end));
                }
                self.drag = Drag::Text;
            }
            Drag::Pan { from, scroll } => {
                self.scroll_to(scroll.0 - f64::from(x - from.0), scroll.1 - f64::from(y - from.1));
                self.drag = Drag::Pan { from, scroll };
            }
            Drag::Stroke { page, mut points } => {
                let p = self.point_in(page, x, y);
                if points.last() != Some(&p) {
                    points.push(p);
                }
                let recent = points.iter().rev().take(RECENT);
                let zones: Vec<RECT> = recent
                    .filter_map(|p| self.rect_on_screen(page, Rect { x0: p.0, y0: p.1, x1: p.0, y1: p.1 }))
                    .collect();
                let thick = (f64::from(self.width) * self.scale()) as i32;
                self.drag = Drag::Stroke { page, points };
                self.redraw_trace(&zones, thick);
                return;
            }
            Drag::Edge => {
                self.drag_edge(x);
                self.drag = Drag::Edge;
            }
            Drag::Shape { page, from, .. } => {
                self.drag = Drag::Shape { page, from, to: self.point_in(page, x, y) };
            }
            Drag::Object { page, target, original, grip, from, .. } => {
                let to = self.point_in(page, x, y);
                let keeps_shape = !is_down(VK_SHIFT);
                let rect = stretch(original, grip, (to.0 - from.0, to.1 - from.1), keeps_shape);
                self.drag = Drag::Object { page, target, original, grip, from, rect };
            }
            Drag::ScrollBar { offset } => {
                if let Some((track, thumb)) = self.scroll_bar() {
                    let free = f64::from(track.bottom - track.top - (thumb.bottom - thumb.top)).max(1.0);
                    let hidden = self.layout.content().1 - self.view().1;
                    self.scroll_to(self.scroll.0, (f64::from(y - track.top) - offset) / free * hidden);
                }
                self.drag = Drag::ScrollBar { offset };
            }
            Drag::Pages { pages, from, .. } => {
                let list = self.side_area();
                let y = y - list.top;
                let edge = self.px(24);
                if y < edge {
                    self.scroll_side(self.side_scroll - edge);
                } else if y > list.bottom - list.top - edge {
                    self.scroll_side(self.side_scroll + edge);
                }
                let can_move = !self.locked && pages.len() < self.layout.len();
                let before = ((y - from).abs() > self.px(6) && can_move).then(|| self.gap_at(y + self.side_scroll));
                self.drag = Drag::Pages { pages, from, before };
            }
            Drag::Signature => {
                let pad = self.pad();
                if let Some(Modal::Signature { strokes, .. }) = &mut self.modal
                    && let Some(stroke) = strokes.last_mut()
                {
                    let p = pad_point(pad, x, y);
                    if stroke.last() != Some(&p) {
                        stroke.push(p);
                    }
                    let (w, h) = ((pad.right - pad.left) as f32, (pad.bottom - pad.top) as f32);
                    let place = |p: &Point| rect(pad.left + (p.0 * w) as i32, pad.top + (p.1 * h) as i32, 0, 0);
                    let zones: Vec<RECT> = stroke.iter().rev().take(RECENT).map(place).collect();
                    self.redraw_trace(&zones, self.px(3));
                }
                self.drag = Drag::Signature;
                return;
            }
        }
        self.redraw();
    }

    /// Se está dibujando a mano: cada punto cuenta.
    pub fn is_tracing(&self) -> bool {
        matches!(self.drag, Drag::Stroke { .. } | Drag::Signature)
    }

    /// Vuelve a dibujar lo último de un trazo.
    fn redraw_trace(&self, zones: &[RECT], thick: i32) {
        let all = zones.iter().copied().reduce(|a, b| RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        });
        if let Some(r) = all {
            // La curva puede salirse un poco del recuadro de sus puntos.
            let room = thick + self.px(6) + (r.right - r.left).max(r.bottom - r.top) / 4;
            self.redraw_zone(gfx::inset(r, -room));
        }
    }

    pub fn mouse_up(&mut self) {
        /// Recorrido mínimo para que un arrastre cuente como figura.
        const MIN_DRAG: f32 = 0.004;
        let measured = self.measure_shown();
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Text => {
                if self.selection.is_some_and(|(a, b)| a == b) {
                    self.selection = None;
                } else if matches!(self.tool, Tool::Markup(_)) {
                    self.mark_selection();
                }
            }
            Drag::Stroke { page, points } if points.len() > 1 => {
                let strokes = vec![smooth(&points)];
                let edit = Edit::Ink { page, strokes, drawn: Drawn { fill: None, ..self.drawn() } };
                self.worker.edit(edit);
            }
            Drag::Shape { page, from, to } if (to.0 - from.0).abs().max((to.1 - from.1).abs()) > MIN_DRAG => {
                self.finish_shape(page, from, to);
            }
            // Sin arrastrar, el clic quita el campo que haya debajo.
            Drag::Shape { page, from, .. } if self.tool == Tool::Field => {
                if self.worker.is_busy() {
                    self.warn("Espera a que termine el trabajo en curso");
                } else {
                    self.worker.order(Order::Field(fields::Change::Remove { page, at: from }));
                }
            }
            Drag::Object { original, rect, .. } if rect != original && measured.is_some() => {
                if let Some((_, m)) = measured {
                    self.replace_measure(m);
                }
            }
            Drag::Object { page, target, original, rect, .. } if rect != original => {
                self.picked = Some((page, target, rect));
                self.worker.edit(Edit::Move { page, target, rect });
                if let Target::Annot(annot) = target {
                    // Al cambiar de tamaño, la letra de un texto también cambia.
                    self.select(page, Some(annot));
                }
            }
            Drag::Pages { before: None, .. } => self.marked = BTreeSet::from([self.mark_anchor]),
            Drag::Pages { pages, before: Some(before), .. } => self.drop_pages(pages, before),
            _ => {}
        }
        self.redraw();
    }

    /// Página ante la que caería lo que se suelta a esa altura de la lista de miniaturas.
    fn gap_at(&self, y: i32) -> usize {
        let tops = self.thumb_tops();
        (0..self.layout.len()).filter(|&p| tops[p] + self.thumb_size(p).1 / 2 < y).count()
    }

    /// Lleva las páginas, en orden, ante la indicada.
    fn drop_pages(&mut self, pages: Vec<usize>, before: usize) {
        let to = before - pages.iter().filter(|&&p| p < before).count();
        if pages.iter().copied().eq(to..to + pages.len()) {
            return;
        }
        if self.worker.is_busy() {
            self.warn("Espera a que termine el trabajo en curso");
            return;
        }
        self.marked = (to..to + pages.len()).collect();
        self.mark_anchor = to;
        self.worker.edit(Edit::MovePages { pages, to });
        self.go_to(to);
    }

    fn finish_shape(&mut self, page: usize, from: Point, to: Point) {
        let drawn = self.drawn();
        let open = Drawn { fill: None, ..drawn };
        let rect = span(from, to);
        let edit = match self.tool {
            Tool::Redact => {
                self.add_marks([(page, rect)]);
                return;
            }
            Tool::Link => {
                self.ask_link(page, rect, None);
                return;
            }
            Tool::Field => {
                self.open_form(FormKind::Field { page, area: rect });
                return;
            }
            Tool::Snapshot => {
                self.worker.change(Change::Snapshot(page, rect, self.layout.rotation()));
                return;
            }
            Tool::Distance => {
                let measured = self.measured(page, vec![from, to], false);
                Edit::Measure { page, measured, replaces: None }
            }
            Tool::Rectangle => Edit::Shape { page, kind: crate::pdfium::Shape::Rectangle, rect, drawn },
            Tool::Ellipse => Edit::Shape { page, kind: crate::pdfium::Shape::Ellipse, rect, drawn },
            Tool::Arrow => Edit::Ink { page, strokes: arrow(from, to, self.aspect(page)), drawn: open },
            Tool::Callout => {
                self.start_inline(page, to, self.text_size, InlineKind::New { arrow_to: Some(from) }, "");
                return;
            }
            _ => Edit::Ink { page, strokes: vec![vec![from, to]], drawn: open },
        };
        self.worker.edit(edit);
        self.adjust_new(page);
    }

    /// Cierra el área marcada y escribe su medida.
    pub(super) fn finish_area(&mut self) {
        let Some((page, points, _)) = self.outline_drawn.take() else { return };
        self.redraw();
        if points.len() < 3 {
            self.warn("Un área necesita al menos tres esquinas");
            return;
        }
        let measured = self.measured(page, points, true);
        self.worker.edit(Edit::Measure { page, measured, replaces: None });
        self.adjust_new(page);
    }

    fn measured(&self, page: usize, points: Vec<Point>, is_area: bool) -> crate::pdfium::Measured {
        let drawn = Drawn { fill: self.fill.filter(|_| is_area), ..self.drawn() };
        let (scale, label) = (self.scale_used(), String::new());
        self.relabel(
            page,
            crate::pdfium::Measured {
                points,
                is_area,
                label,
                ends: self.ends,
                scale,
                drawn,
                size: self.label_size,
                is_above: self.is_above,
            },
        )
    }

    pub(super) fn scale_used(&self) -> Scale {
        self.settings.borrow().scale.unwrap_or_default()
    }

    /// Tamaño de una página en puntos.
    pub(super) fn paper(&self, page: usize) -> (f64, f64) {
        self.layout.sizes().get(page).map_or((1.0, 1.0), |s| (s.0.into(), s.1.into()))
    }

    pub fn wheel(&mut self, notches: f64, at: (i32, i32), zoom: bool, sideways: bool) {
        let area = self.area();
        if self.modal.is_some() {
            self.scroll_form((-notches * self.line()) as i32);
        } else if let Some(slides) = &mut self.slides {
            slides.wheel += notches;
            if slides.wheel.abs() >= 1.0 {
                let forward = slides.wheel < 0.0;
                slides.wheel = 0.0;
                self.step_slide(forward);
            }
        } else if self.has_elements() && (area.right..self.elements_panel().right).contains(&at.0) {
            self.scroll_elements((-notches * self.line() * 1.5) as i32);
        } else if self.has_chat() && at.0 >= area.right {
            self.scroll_chat((-notches * self.line() * 1.5) as i32);
        } else if self.has_side() && at.0 < area.left {
            let step = (notches * self.line() * 2.0) as i32;
            self.scroll_side(self.side_scroll - step);
        } else if zoom {
            self.zoom_by(ZOOM_STEP.powf(notches), (f64::from(at.0 - area.left), f64::from(at.1 - area.top)));
        } else if sideways {
            self.scroll_by(-notches * self.line() * 2.0, 0.0);
        } else {
            self.scroll_by(0.0, -notches * self.line() * 2.5);
        }
    }

    fn picked_grip(&self, x: i32, y: i32) -> Option<Grip> {
        let (page, _, rect) = self.picked.filter(|_| self.can_move_picked() && !self.is_awaiting)?;
        let Some((_, m)) = self.measure_shown() else { return self.grip_at(page, rect, x, y) };
        let near = self.px(9);
        let is_near = |p: &Point| {
            self.rect_on_screen(page, Rect { x0: p.0, y0: p.1, x1: p.0, y1: p.1 })
                .is_some_and(|r| (x - r.left).abs() <= near && (y - r.top).abs() <= near)
        };
        let point = m.points.iter().position(is_near).map(Grip::Point);
        point.or_else(|| self.grip_at(page, rect, x, y).map(|_| Grip::Body))
    }

    /// Medida elegida, tal como quedaría si se suelta ahora lo que se arrastra.
    pub(super) fn measure_shown(&self) -> Option<(usize, crate::pdfium::Measured)> {
        let page = self.picked?.0;
        let mut m = self.picked_info()?.measured.as_deref()?.clone();
        if let Drag::Object { original, rect, grip, .. } = &self.drag {
            let by = (rect.x0 - original.x0, rect.y0 - original.y0);
            for (i, p) in m.points.iter_mut().enumerate() {
                if matches!(grip, Grip::Point(g) if *g != i) {
                    continue;
                }
                *p = ((p.0 + by.0).clamp(0.0, 1.0), (p.1 + by.1).clamp(0.0, 1.0));
            }
        }
        Some((page, m))
    }

    fn is_over_element(&self, x: i32, y: i32) -> bool {
        let is_strict = self.tool == Tool::Select;
        self.on_page(x, y).is_some_and(|(page, at)| self.element_at(page, at, is_strict).is_some())
    }

    /// Está a la vista y, si hay varios iguales, es el que se acaba de usar.
    fn is_near(&self, r: RECT) -> bool {
        let mut p = POINT::default();
        // SAFETY: ventana propia y punto local.
        unsafe {
            GetCursorPos(&mut p);
            ScreenToClient(self.hwnd, &mut p);
        }
        contains(&r, p.x, p.y)
            || !self.hots.iter().any(|h| matches!(h.item, Item::Font | Item::Size) && contains(&h.rect, p.x, p.y))
    }

    /// Forma del cursor para un punto de la ventana.
    pub fn cursor(&self, x: i32, y: i32) -> Pointer {
        if self.is_presenting() && self.modal.is_none() {
            return Pointer::Arrow;
        }
        if let Some(item) = self.item_at(x, y) {
            return if self.is_enabled(item) { Pointer::Hand } else { Pointer::Arrow };
        }
        if self.modal.is_some() {
            let drawing = matches!(self.modal, Some(Modal::Signature { .. })) && contains(&self.pad(), x, y);
            return if drawing { Pointer::Cross } else { Pointer::Arrow };
        }
        if matches!(self.drag, Drag::Edge) || self.inline_edge().is_some_and(|r| contains(&r, x, y)) {
            return Pointer::Widen;
        }
        let on_bar = self.scroll_bar().is_some_and(|(track, _)| contains(&track, x, y));
        if !contains(&self.area(), x, y) || on_bar {
            return Pointer::Arrow;
        }
        let over_text = || {
            self.page_point(x, y).is_some_and(|(p, (fx, fy))| self.pages.get(&p).is_some_and(|i| i.text.hits(fx, fy)))
        };
        match self.tool {
            Tool::Hand => Pointer::Hand,
            Tool::Select | Tool::EditObject if self.picked_grip(x, y).is_some() => match self.picked_grip(x, y) {
                Some(Grip::Corner(right, bottom)) => Pointer::Resize { rising: right != bottom },
                _ => Pointer::Move,
            },
            Tool::Select | Tool::EditObject if self.is_over_element(x, y) => Pointer::Move,
            Tool::Select if self.link_at(x, y).is_some() => Pointer::Hand,
            Tool::Select | Tool::Markup(_) | Tool::EditText | Tool::Paragraph if over_text() => Pointer::Text,
            Tool::Select | Tool::Markup(_) | Tool::EditText | Tool::Paragraph => Pointer::Arrow,
            Tool::TextBox => Pointer::Text,
            Tool::EditObject => Pointer::Arrow,
            _ => Pointer::Cross,
        }
    }

    /// Marca para censurar todas las coincidencias de la búsqueda.
    fn mark_hits(&mut self) {
        if self.hits.is_stale {
            self.search_changed();
            self.warn("El documento cambió y se está buscando de nuevo. Pulsa otra vez «Marcar búsqueda»");
        } else if self.hits.searching {
            self.warn("Espera a que termine la búsqueda");
        } else if self.hits.total == 0 {
            self.warn("Escribe antes en el buscador lo que quieras censurar, por ejemplo un nombre");
        } else {
            let all = self.hits.pages.iter().flat_map(|(&p, hits)| hits.iter().flatten().map(move |r| (p, *r)));
            let found: Vec<_> = all.collect();
            self.add_marks(found);
            self.tell(&format!("{} coincidencias marcadas. Revísalas y pulsa «Aplicar censura»", self.hits.total));
        }
    }

    // ---- Selección ----

    pub(super) fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let (a, b) = (a.min(b), a.max(b));
        let parts: Vec<String> = (a.0..=b.0)
            .filter_map(|p| self.pages.get(&p).map(|i| (p, &i.text)))
            .map(|(p, t)| {
                let first = if p == a.0 { a.1 } else { 0 };
                let last = if p == b.0 { b.1 } else { t.chars.len().saturating_sub(1) };
                t.slice(first, last)
            })
            .collect();
        Some(parts.join("\r\n")).filter(|s| !s.is_empty())
    }

    pub(super) fn selection_rects(&self, page: usize) -> Vec<Rect> {
        let Some((a, b)) = self.selection.filter(|(a, b)| a != b) else { return Vec::new() };
        let (a, b) = (a.min(b), a.max(b));
        let Some(info) = self.pages.get(&page).filter(|_| (a.0..=b.0).contains(&page)) else { return Vec::new() };
        let first = if page == a.0 { a.1 } else { 0 };
        let last = if page == b.0 { b.1 } else { info.text.chars.len().saturating_sub(1) };
        info.text.rects(first, last)
    }

    /// Aplica la marca activa al texto seleccionado, página por página.
    fn mark_selection(&mut self) {
        let (Tool::Markup(kind), Some((a, b))) = (self.tool, self.selection) else { return };
        let color = if kind == Markup::Highlight { self.highlight } else { self.color };
        let edits: Vec<Edit> = (a.0.min(b.0)..=a.0.max(b.0))
            .map(|page| (page, self.selection_rects(page)))
            .filter(|(_, rects)| !rects.is_empty())
            .map(|(page, rects)| Edit::Markup { page, kind, rects, color })
            .collect();
        self.selection = None;
        if !edits.is_empty() {
            self.worker.change(Change::Edit(edits));
        }
    }
}

/// Azul oscuro de tinta para las firmas dibujadas.
pub(super) const SIGNATURE_INK: Rgb = Rgb(16, 42, 120);

fn pad_point(pad: RECT, x: i32, y: i32) -> Point {
    let f = |v: i32, a: i32, b: i32| ((v - a) as f32 / (b - a).max(1) as f32).clamp(0.0, 1.0);
    (f(x, pad.left, pad.right), f(y, pad.top, pad.bottom))
}

fn span(a: Point, b: Point) -> Rect {
    Rect { x0: a.0.min(b.0), y0: a.1.min(b.1), x1: a.0.max(b.0), y1: a.1.max(b.1) }
}

/// Mueve o estira un rectángulo sin salirse de la página ni quedar invertido.
fn stretch(r: Rect, grip: Grip, (dx, dy): Point, keeps_shape: bool) -> Rect {
    const MIN: f32 = 0.01;
    let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
    match grip {
        // Un punto se mueve libre: cada medida ya lo retiene dentro de la página.
        Grip::Point(_) => Rect { x0: r.x0 + dx, y0: r.y0 + dy, x1: r.x1 + dx, y1: r.y1 + dy },
        Grip::Body => {
            let x0 = (r.x0 + dx).clamp(0.0, (1.0 - w).max(0.0));
            let y0 = (r.y0 + dy).clamp(0.0, (1.0 - h).max(0.0));
            Rect { x0, y0, x1: x0 + w, y1: y0 + h }
        }
        Grip::Corner(right, bottom) => {
            let room_x = if right { 1.0 - r.x0 } else { r.x1 };
            let room_y = if bottom { 1.0 - r.y0 } else { r.y1 };
            let mut nw = (w + if right { dx } else { -dx }).clamp(MIN, room_x.max(MIN));
            let mut nh = (h + if bottom { dy } else { -dy }).clamp(MIN, room_y.max(MIN));
            if keeps_shape && w > 0.0 && h > 0.0 {
                let k = (nw / w).max(nh / h).min(room_x / w).min(room_y / h);
                (nw, nh) = (w * k, h * k);
            }
            let (x0, x1) = if right { (r.x0, r.x0 + nw) } else { (r.x1 - nw, r.x1) };
            let (y0, y1) = if bottom { (r.y0, r.y0 + nh) } else { (r.y1 - nh, r.y1) };
            Rect { x0, y0, x1, y1 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretching_keeps_shape_and_stays_on_the_page() {
        let r = Rect { x0: 0.2, y0: 0.2, x1: 0.4, y1: 0.3 };
        let moved = stretch(r, Grip::Body, (0.9, -0.9), true);
        assert!((moved.x1 - 1.0).abs() < 1e-6 && moved.y0 == 0.0 && (moved.x1 - moved.x0 - 0.2).abs() < 1e-6);
        let big = stretch(r, Grip::Corner(true, true), (0.2, 0.0), true);
        assert!((big.x1 - 0.6).abs() < 1e-6 && (big.y1 - 0.4).abs() < 1e-6, "{big:?}");
        let tiny = stretch(r, Grip::Corner(false, false), (0.9, 0.9), false);
        assert!(tiny.x1 > tiny.x0 && tiny.y1 > tiny.y0 && tiny.x1 == r.x1, "{tiny:?}");
        let limit = stretch(r, Grip::Corner(true, true), (5.0, 5.0), true);
        assert!(limit.x1 <= 1.0001 && limit.y1 <= 1.0001, "{limit:?}");
    }
}
