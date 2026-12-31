//! Lo que ven los lectores de pantalla y el recorrido de la ventana con el teclado.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{Action as Request, Live, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};

use super::bar::Drop;
use super::form::Look;
use super::*;
use crate::i18n::tr;

const ROOT: NodeId = NodeId(1);
const DOCUMENT: NodeId = NodeId(2);
const TEXT: NodeId = NodeId(3);
const STATUS: NodeId = NodeId(4);

fn bounds(r: RECT) -> accesskit::Rect {
    accesskit::Rect { x0: r.left.into(), y0: r.top.into(), x1: r.right.into(), y1: r.bottom.into() }
}

/// Nombre de un color de la paleta.
fn color_name(c: Rgb) -> &'static str {
    const NAMES: [&str; 24] = [
        "Amarillo",
        "Verde",
        "Celeste",
        "Rosado",
        "Rojo",
        "Azul",
        "Negro",
        "Blanco",
        "Ámbar",
        "Naranja",
        "Violeta",
        "Fucsia",
        "Turquesa",
        "Verde oscuro",
        "Marrón",
        "Gris",
        "Amarillo claro",
        "Naranja claro",
        "Rojo claro",
        "Rosado claro",
        "Violeta claro",
        "Azul claro",
        "Turquesa claro",
        "Gris claro",
    ];
    super::bar::PALETTE.iter().position(|x| *x == c).map_or("Color", |i| NAMES[i])
}

impl App {
    /// Nombre completo de un elemento, con lo que se ve y lo que hace.
    pub(super) fn item_name(&self, item: Item) -> String {
        match item {
            Item::Ribbon(b) | Item::Small(b) | Item::Card(b) => match b.label {
                "" => b.hint.to_owned(),
                label => format!("{label}: {}", b.hint),
            },
            Item::OpenBig => "Abrir PDF".into(),
            Item::Tab(tab) => {
                ribbon::TABS.iter().find(|t| t.0 == tab).map_or_else(String::new, |t| format!("Pestaña {}", t.1))
            }
            Item::MoreTabs => "Más pestañas".into(),
            Item::Color(c) => format!("Color {}", color_name(c).to_lowercase()),
            Item::Width(w) => format!("Grosor {w} puntos"),
            Item::Font => format!("Tipo de letra: {}", self.font),
            Item::Size => format!("Letra de {} puntos", self.size_shown()),
            Item::Bold => "Negrita".into(),
            Item::Italic => "Cursiva".into(),
            Item::Underline => "Subrayado".into(),
            Item::Strike => "Tachado".into(),
            Item::Above(is_above) => if is_above { "Valor arriba" } else { "Valor abajo" }.into(),
            Item::Flush(f) => match f {
                Flush::Left => "Alinear a la izquierda",
                Flush::Center => "Centrar",
                Flush::Right => "Alinear a la derecha",
                Flush::Justify => "Justificar",
            }
            .into(),
            Item::Spacing(s) => format!("Interlineado {}", bar::spacing_text(s)),
            Item::List(m) => match m {
                ListMark::None => "Sin lista",
                ListMark::Dot => "Viñetas de punto",
                ListMark::Circle => "Viñetas de círculo",
                ListMark::Square => "Viñetas de cuadrado",
                ListMark::Dash => "Viñetas de guion",
                ListMark::Number => "Lista con números",
                ListMark::Letter => "Lista con letras",
                ListMark::Roman => "Lista con números romanos",
            }
            .into(),
            Item::Case(case) => Case::ALL.iter().find(|c| c.0 == case).map_or("", |c| c.1).into(),
            Item::Drop(d) => match d {
                Drop::Color => "Color",
                Drop::Line => "Tipo y grosor de línea",
                Drop::Fill => "Relleno",
                Drop::Opacity => "Opacidad",
                Drop::Ends => "Remates",
                Drop::Scale => "Escala y unidad",
                Drop::Flush => "Alineación",
                Drop::List => "Viñetas y numeración",
                Drop::Spacing => "Interlineado",
                Drop::Case => "Mayúsculas y minúsculas",
            }
            .into(),
            Item::Dash(d) => match d {
                Dash::Solid => "Línea continua",
                Dash::Dashed => "Línea de rayas",
                Dash::Dotted => "Línea de puntos",
            }
            .into(),
            Item::Fill(None) => "Sin relleno".into(),
            Item::Fill(Some(c)) => format!("Relleno {}", color_name(c).to_lowercase()),
            Item::Opacity(o) => format!("Opacidad {o} %"),
            Item::Ends(e) => match e {
                Ends::Arrows => "Remates con flechas",
                Ends::Ticks => "Remates con topes",
                Ends::Dots => "Remates con puntos",
                Ends::Plain => "Sin remates",
            }
            .into(),
            Item::Unit(u) => format!("Unidad {}", crate::measure::UNITS[u].0),
            Item::Ratio(r) => format!("Escala 1:{r}"),
            Item::MoreScales => "Otra escala…".into(),
            Item::Accept => "Listo (Intro)".into(),
            Item::CornerBack => "Quitar la última esquina".into(),
            Item::ElementsClose => "Cerrar el panel de elementos".into(),
            Item::EditPicked => self.edit_label().into(),
            Item::DeletePicked | Item::ElementDelete(_) => "Eliminar".into(),
            Item::ElementEdit(_) => "Editar".into(),
            Item::Element(i) => self.element_name(i),
            Item::Side(Side::Thumbs) => "Panel de páginas".into(),
            Item::Side(Side::Outline) => "Panel de índice".into(),
            Item::Side(Side::Signatures) => "Panel de firmas".into(),
            Item::Recent(i) => {
                let settings = self.settings.borrow();
                settings.recent.get(i).map_or_else(String::new, |r| format!("Reciente: {}", r.path.display()))
            }
            Item::Reopen => "Reabrir los documentos de la última vez".into(),
            Item::Banner => self.signature_summary().1,
            Item::Doc(i) => format!("Documento {}", self.docs.get(i).map_or("", String::as_str)),
            Item::DocClose(i) => format!("Cerrar {}", self.docs.get(i).map_or("", String::as_str)),
            Item::Field(i) => match &self.modal {
                Some(Modal::Form(f)) => {
                    f.fields.get(i).map_or_else(String::new, |f| format!("{}: {}", f.label, f.text))
                }
                _ => String::new(),
            },
            Item::ModalOk => self.accept_label().into(),
            Item::ModalCancel => self.cancel_label().unwrap_or_default().into(),
            Item::ModalClose => "Cerrar el cuadro".into(),
            Item::Danger => crate::threats::summary(&self.threats),
            Item::DangerClose | Item::UpdateClose => "Ocultar el aviso".into(),
            Item::Update => "Actualizar".into(),
            Item::UpdateNotes => "Ver novedades".into(),
            Item::ModalClear => "Limpiar".into(),
            Item::ModalKeep => "Guardar esta firma para reutilizarla".into(),
            Item::Choice(row, option) => match &self.modal {
                Some(Modal::Form(f)) => f.rows.get(row).map_or_else(String::new, |r| {
                    let title = r.options.get(option).map_or("", |o| &o.title);
                    match r.look {
                        Look::Switch => r.label.to_owned(),
                        _ if r.label.is_empty() => title.to_owned(),
                        _ => format!("{}: {title}", r.label),
                    }
                }),
                _ => String::new(),
            },
            Item::Saved(i) => format!("Usar la firma guardada {}", i + 1),
            Item::Forget(i) => format!("Borrar la firma guardada {}", i + 1),
            Item::ToastOpen => "Abrir el resultado".into(),
            Item::ToastShow => "Mostrar en carpeta".into(),
            Item::ToastClose => "Cerrar el aviso".into(),
            item => self.chat_name(item),
        }
    }

    /// Si un elemento está elegido, para los que lo pueden estar.
    fn item_state(&self, item: Item) -> Option<bool> {
        match item {
            Item::Ribbon(b) | Item::Small(b) => match b.cmd {
                Cmd::Tool(_) | Cmd::Columns(_) | Cmd::Tint(_) | Cmd::AutoScroll | Cmd::FitWidth | Cmd::FitPage => {
                    Some(self.is_active(b.cmd))
                }
                _ => None,
            },
            Item::Tab(t) => Some(self.tab == t),
            Item::Side(s) => Some(self.side == s),
            Item::Doc(i) => Some(self.doc_at == i),
            Item::Color(c) => Some(c == if self.uses_highlight() { self.highlight } else { self.color }),
            Item::Width(w) => Some(self.width == w),
            Item::Dash(_)
            | Item::Fill(_)
            | Item::Opacity(_)
            | Item::Ends(_)
            | Item::Above(_)
            | Item::Unit(_)
            | Item::Ratio(_)
            | Item::Flush(_)
            | Item::Spacing(_)
            | Item::Drop(_) => Some(self.is_chosen(item)),
            Item::Bold => Some(self.bold),
            Item::Italic => Some(self.italic),
            Item::Underline => Some(self.flow.underline),
            Item::Strike => Some(self.flow.strike),
            Item::Element(i) => Some(self.is_element_picked(i)),
            Item::ModalKeep => Some(matches!(self.modal, Some(Modal::Signature { keep: true, .. }))),
            Item::Choice(row, option) => match &self.modal {
                Some(Modal::Form(f)) => Some(f.rows.get(row).is_some_and(|r| match r.look {
                    Look::Checks => r.is_marked(option),
                    _ => r.chosen == option,
                })),
                _ => None,
            },
            _ => None,
        }
    }

    /// Las opciones de esa fila se marcan y desmarcan por separado.
    fn has_marks(&self, row: usize) -> bool {
        let Some(Modal::Form(f)) = &self.modal else { return false };
        f.rows.get(row).is_some_and(|r| matches!(r.look, Look::Switch | Look::Checks))
    }

    /// Elementos que se pueden usar ahora, con un identificador estable.
    fn items(&self) -> Vec<(NodeId, Hot)> {
        let mut used = HashSet::from([ROOT, DOCUMENT, TEXT, STATUS]);
        let modal = self.modal.is_some();
        let mut hots: Vec<Hot> = self.all_hots().into_iter().filter(|h| !modal || h.item.is_modal()).collect();
        // Orden de lectura: por filas de arriba abajo y, en cada una, de izquierda a derecha.
        let middle = |h: &Hot| (h.rect.top + h.rect.bottom) / 2;
        hots.sort_by_key(middle);
        for row in hots.chunk_by_mut(|a, b| middle(b) - middle(a) < self.px(8)) {
            row.sort_by_key(|h| h.rect.left);
        }
        hots.iter()
            .map(|h| {
                let mut hasher = DefaultHasher::new();
                (std::mem::discriminant(&h.item), self.item_name(h.item)).hash(&mut hasher);
                let mut id = NodeId(hasher.finish());
                while !used.insert(id) {
                    id = NodeId(id.0.wrapping_add(1));
                }
                (id, *h)
            })
            .collect()
    }

    /// Descripción completa de la ventana.
    pub fn tree(&self) -> TreeUpdate {
        let mut nodes = Vec::new();
        let mut children = Vec::new();
        let mut focus = ROOT;
        for (id, hot) in self.items() {
            let state = self.item_state(hot.item);
            let role = match hot.item {
                Item::Tab(_) | Item::Side(_) | Item::Doc(_) => Role::Tab,
                Item::Choice(row, _) if self.has_marks(row) => Role::CheckBox,
                Item::Choice(..) | Item::Color(_) | Item::Width(_) | Item::Above(_) => Role::RadioButton,
                Item::Bold | Item::Italic | Item::Underline | Item::Strike => Role::CheckBox,
                Item::ModalKeep => Role::CheckBox,
                _ => Role::Button,
            };
            let mut node = Node::new(role);
            node.set_label(tr(&self.item_name(hot.item)).into_owned());
            node.set_bounds(bounds(hot.rect));
            node.add_action(Request::Click);
            node.add_action(Request::Focus);
            match state {
                Some(on) if role == Role::Tab => node.set_selected(on),
                Some(on) => node.set_toggled(if on { Toggled::True } else { Toggled::False }),
                None => {}
            }
            if !self.is_enabled(hot.item) {
                node.set_disabled();
            }
            if self.focused == Some(hot.item) {
                focus = id;
            }
            children.push(id);
            nodes.push((id, node));
        }
        if self.is_ready() && self.modal.is_none() {
            let page = self.current_page();
            let mut document = Node::new(Role::Document);
            let label = format!("{}, página {} de {}", self.file_name(), page + 1, self.layout.len());
            document.set_label(tr(&label).into_owned());
            document.set_bounds(bounds(self.area()));
            let text = self.pages.get(&page).map(|p| p.text.slice(0, usize::MAX - 1)).unwrap_or_default();
            let mut content = Node::new(Role::Label);
            content.set_value(if text.trim().is_empty() {
                tr("Esta página no tiene texto. Si es un escaneo, usa «Reconocer texto».").into_owned()
            } else {
                text
            });
            content.set_bounds(bounds(self.area()));
            document.set_children(vec![TEXT]);
            nodes.extend([(DOCUMENT, document), (TEXT, content)]);
            children.push(DOCUMENT);
        }
        let mut status = Node::new(Role::Status);
        status.set_value(self.spoken_status());
        status.set_live(Live::Polite);
        nodes.push((STATUS, status));
        children.push(STATUS);
        let mut root = Node::new(Role::Window);
        root.set_label(self.title());
        root.set_children(children);
        nodes.push((ROOT, root));
        TreeUpdate { nodes, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus }
    }

    /// Avisos, progreso y mensajes de la pantalla.
    fn spoken_status(&self) -> String {
        let modal = match &self.modal {
            Some(Modal::Form(f)) => {
                let field = f.fields.get(f.active).filter(|_| self.focused.is_none());
                let facts = f.rows.iter().filter(|r| r.look == Look::Facts).flat_map(|r| &r.options);
                let facts: String = facts.map(|o| format!("{}: {}. ", tr(&o.title), tr(&o.detail))).collect();
                let label = field.map_or("", |f| f.label);
                // Al recorrer los resultados con las flechas el foco sigue en el campo: se dice cuál es.
                let found = f.rows.first().filter(|_| f.is_finder()).and_then(|r| r.options.get(r.chosen));
                let found = found.map_or_else(String::new, |o| format!(". {}: {}", tr(&o.title), tr(&o.detail)));
                format!("{}. {}. {facts}{}{found}", tr(f.title), tr(&f.message()), tr(label))
            }
            Some(Modal::Text { title, .. }) => tr(title).into_owned(),
            Some(Modal::Signature { .. }) => tr("Dibuja tu firma con el ratón").into_owned(),
            None => String::new(),
        };
        let state = match &self.state {
            State::Password { .. } | State::Failed(_) | State::Loading => self.start_message(),
            _ => String::new(),
        };
        let toast = self.toast.as_ref().map(|t| t.text.clone()).unwrap_or_default();
        let notice = self.notice.as_ref().map(|n| n.0.clone()).unwrap_or_default();
        let progress = self.progress.clone().unwrap_or_default();
        let [state, toast, notice, progress] = [state, toast, notice, progress].map(|s| tr(&s).into_owned());
        [modal, state, notice, toast, progress, self.spoken_answer()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(". ")
    }

    /// Atiende una petición de un lector de pantalla.
    pub fn on_request(&mut self, id: u64, clicks: bool) -> Option<Action> {
        let item = self.items().into_iter().find(|(i, _)| i.0 == id).map(|(_, h)| h.item)?;
        if clicks {
            return self.click_item(item);
        }
        self.focused = Some(item);
        self.reveal_in_form(item);
        self.redraw();
        None
    }

    // ---- Recorrido con el teclado ----

    pub fn has_focus_ring(&self) -> bool {
        self.focused.is_some()
    }

    pub fn clear_focus_ring(&mut self) {
        if self.focused.take().is_some() {
            self.redraw();
        }
    }

    /// Pasa al elemento siguiente o al anterior, en el orden en que se leen.
    pub fn step_focus(&mut self, forward: bool) {
        let items = self.items().into_iter().map(|(_, h)| h.item);
        let items: Vec<Item> = items.filter(|i| self.is_enabled(*i) && !matches!(i, Item::Field(_))).collect();
        // Los campos de un cuadro van antes que sus botones.
        let (count, active) = match &self.modal {
            Some(Modal::Text { .. }) => (1, 0),
            Some(Modal::Form(f)) => (f.fields.len(), f.active),
            _ => (0, 0),
        };
        let has_field = count > 0;
        if self.focused.is_none() && has_field && if forward { active + 1 < count } else { active > 0 } {
            self.activate_field(if forward { active + 1 } else { active - 1 });
            return;
        }
        let now = self.focused.and_then(|f| items.iter().position(|i| *i == f));
        let last = items.len().saturating_sub(1);
        let next = match (now, forward) {
            // El campo de texto del cuadro también forma parte del recorrido.
            (Some(i), true) if i == last && has_field => None,
            (Some(0), false) if has_field => None,
            (Some(i), true) => Some(if i == last { 0 } else { i + 1 }),
            (Some(0), false) | (None, false) => Some(last),
            (Some(i), false) => Some(i - 1),
            (None, true) => Some(0),
        };
        self.focused = next.and_then(|i| items.get(i)).copied();
        if self.focused.is_none() && has_field {
            self.activate_field(if forward { 0 } else { count - 1 });
            return;
        }
        if let Some(item) = self.focused {
            self.reveal_in_form(item);
        }
        self.focus_document();
        self.redraw();
    }

    /// Pulsa el elemento con el foco.
    pub fn press_focus(&mut self) -> Option<Action> {
        let item = self.focused.filter(|i| self.is_enabled(*i))?;
        self.click_item(item)
    }
}
