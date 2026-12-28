//! Conexión con los lectores de pantalla de Windows (UI Automation).
//!
//! No se carga nada hasta que uno de ellos pregunta por la ventana.

use std::cell::RefCell;

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CAccPropServices, IAccPropServices, Name_Property_GUID};
use windows::core::HSTRING;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, OBJID_CLIENT, PostMessageW};

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
}

/// Reenvía las peticiones a la ventana: pueden llegar desde otro hilo.
struct Forward {
    window: isize,
    message: u32,
}

impl ActionHandler for Forward {
    fn do_action(&mut self, request: ActionRequest) {
        let clicks = match request.action {
            accesskit::Action::Click => 1,
            accesskit::Action::Focus => 0,
            _ => return,
        };
        // SAFETY: solo se envían enteros; si la ventana ya no existe, el mensaje se descarta.
        unsafe { PostMessageW(self.window as HWND, self.message, clicks, request.target_node.0 as isize) };
    }
}

struct Tree<F>(F);

impl<F: FnMut() -> Option<TreeUpdate>> ActivationHandler for Tree<F> {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        (self.0)()
    }
}

/// Responde a `WM_GETOBJECT`. `message` es el mensaje con el que se devuelven las peticiones.
pub fn on_get_object(
    window: HWND,
    message: u32,
    wp: usize,
    lp: isize,
    tree: impl FnMut() -> Option<TreeUpdate>,
) -> Option<isize> {
    /// Identificador con el que pregunta UI Automation.
    const UIA_ROOT: i32 = -25;
    if ![UIA_ROOT, OBJID_CLIENT].contains(&(lp as i32)) {
        return None;
    }
    // La respuesta se entrega fuera del préstamo: Windows puede volver a preguntar mientras tanto.
    let answer = ADAPTER.with(|a| {
        let mut slot = a.try_borrow_mut().ok()?;
        let adapter = slot.get_or_insert_with(|| {
            // SAFETY: consulta sin punteros.
            let is_focused = unsafe { GetForegroundWindow() } == window;
            let handler = Forward { window: window as isize, message };
            Adapter::new(accesskit_windows::HWND(window), is_focused, handler)
        });
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut Tree(tree))
    })?;
    let result: LRESULT = answer.into();
    Some(result.0)
}

/// Comunica los cambios de la ventana, si hay alguien escuchando.
pub fn update(tree: impl FnOnce() -> Option<TreeUpdate>) {
    let events = ADAPTER.with(|a| {
        let mut slot = a.try_borrow_mut().ok()?;
        let adapter = slot.as_mut()?;
        let tree = tree()?;
        adapter.update_if_active(|| tree)
    });
    if let Some(events) = events {
        events.raise();
    }
}

pub fn set_focused(is_focused: bool) {
    let events = ADAPTER.with(|a| {
        a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().and_then(|a| a.update_window_focus_state(is_focused)))
    });
    if let Some(events) = events {
        events.raise();
    }
}

/// Pone nombre a los campos de texto, que Windows expone por su cuenta. Requiere COM iniciado.
pub fn name_fields(fields: &[(HWND, &str)]) {
    // SAFETY: objeto COM de Windows usado desde el hilo que inició COM, con ventanas propias.
    let result = unsafe {
        CoCreateInstance::<_, IAccPropServices>(&CAccPropServices, None, CLSCTX_INPROC_SERVER).and_then(|services| {
            fields.iter().try_for_each(|(window, name)| {
                let window = accesskit_windows::HWND(*window);
                services.SetHwndPropStr(window, OBJID_CLIENT as u32, 0, Name_Property_GUID, &HSTRING::from(*name))
            })
        })
    };
    if let Err(e) = result {
        crate::log::error("accesibilidad", &e.message());
    }
}
