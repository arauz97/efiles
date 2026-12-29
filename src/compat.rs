//! Adaptadores para ejecutar con GTK 4.8 y libadwaita 1.2 (Debian 12 y similares).
//! Sustituyen widgets que solo existen en libadwaita ≥ 1.4 con equivalentes sencillos.
use adw::prelude::*;

/// Fila con interruptor (equivalente a `AdwSwitchRow`, que es de libadwaita 1.4).
pub fn switch_row() -> adw::ActionRow {
    let row = adw::ActionRow::new();
    let sw = gtk::Switch::new();
    sw.set_valign(gtk::Align::Center);
    row.add_suffix(&sw);
    row.set_activatable_widget(Some(&sw));
    row
}

/// Fila con selector numérico (equivalente a `AdwSpinRow`).
pub fn spin_row(min: f64, max: f64, step: f64) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    let sp = gtk::SpinButton::with_range(min, max, step);
    sp.set_valign(gtk::Align::Center);
    sp.set_numeric(true);
    row.add_suffix(&sp);
    row.set_activatable_widget(Some(&sp));
    row
}

/// Métodos con los nombres de `AdwSwitchRow` / `AdwSpinRow` sobre una `ActionRow`.
pub trait RowExt {
    fn switch(&self) -> Option<gtk::Switch>;
    fn spin(&self) -> Option<gtk::SpinButton>;
    fn set_active(&self, on: bool) {
        if let Some(s) = self.switch() {
            s.set_active(on);
        }
    }
    fn is_active(&self) -> bool {
        self.switch().map(|s| s.is_active()).unwrap_or(false)
    }
    fn connect_active_notify<F: Fn(&Self) + 'static>(&self, f: F)
    where
        Self: Clone + 'static,
    {
        if let Some(s) = self.switch() {
            let me = self.clone();
            s.connect_active_notify(move |_| f(&me));
        }
    }
    fn set_value(&self, v: f64) {
        if let Some(s) = self.spin() {
            s.set_value(v);
        }
    }
    fn value(&self) -> f64 {
        self.spin().map(|s| s.value()).unwrap_or(0.0)
    }
    fn connect_value_notify<F: Fn(&Self) + 'static>(&self, f: F)
    where
        Self: Clone + 'static,
    {
        if let Some(s) = self.spin() {
            let me = self.clone();
            s.connect_value_notify(move |_| f(&me));
        }
    }
}

impl RowExt for adw::ActionRow {
    fn switch(&self) -> Option<gtk::Switch> {
        self.activatable_widget().and_downcast::<gtk::Switch>()
    }
    fn spin(&self) -> Option<gtk::SpinButton> {
        self.activatable_widget().and_downcast::<gtk::SpinButton>()
    }
}

/// Contenedor con barra superior, contenido y barra inferior (equivalente a `AdwToolbarView`).
#[derive(Clone)]
pub struct ToolbarView {
    pub root: gtk::Box,
    top: gtk::Box,
    content: gtk::Box,
}

impl ToolbarView {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let top = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_vexpand(true);
        content.set_hexpand(true);
        root.append(&top);
        root.append(&content);
        root.append(&bottom);
        Self { root, top, content }
    }
    pub fn add_top_bar(&self, w: &impl IsA<gtk::Widget>) {
        self.top.append(w);
    }
    pub fn set_content(&self, w: Option<&impl IsA<gtk::Widget>>) {
        while let Some(c) = self.content.first_child() {
            self.content.remove(&c);
        }
        if let Some(w) = w {
            w.set_vexpand(true);
            self.content.append(w);
        }
    }
}
