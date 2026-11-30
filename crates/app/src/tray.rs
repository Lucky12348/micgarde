//! Icône de la zone de notification et son menu rapide.

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::icon::{self, MicState};

pub const MENU_OPEN: &str = "open";
pub const MENU_TOGGLE: &str = "toggle";
pub const MENU_NOISE: &str = "noise";
pub const MENU_QUIT: &str = "quit";

pub struct Tray {
    icon: TrayIcon,
    toggle: MenuItem,
    noise: CheckMenuItem,
    icons: [Icon; 3],
    state: Option<MicState>,
}

fn make_icon(state: MicState) -> Icon {
    Icon::from_rgba(icon::render(32, state), 32, 32).expect("icône valide")
}

impl Tray {
    /// `on_click` : clic gauche (bascule le micro) ; `on_menu` : entrée choisie. Appelés depuis
    /// n'importe quel thread : ils doivent seulement poster vers le thread UI.
    pub fn new(on_click: fn(), on_menu: fn(&str)) -> Result<Tray, String> {
        let open = MenuItem::with_id(MENU_OPEN, "Ouvrir MicGarde", true, None);
        let toggle = MenuItem::with_id(MENU_TOGGLE, "Couper le micro", true, None);
        let noise = CheckMenuItem::with_id(MENU_NOISE, "Réduction de bruit", true, true, None);
        let quit = MenuItem::with_id(MENU_QUIT, "Quitter", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &toggle, &noise, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                on_click(); // un double-clic envoie deux clics simples : pas d'action dédiée
            }
        }));
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| on_menu(event.id.0.as_str()))));

        let icons = [make_icon(MicState::Live), make_icon(MicState::Muted), make_icon(MicState::Missing)];
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("MicGarde")
            .with_icon(icons[2].clone())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { icon, toggle, noise, icons, state: None })
    }

    /// `key` : raccourci affiché à droite de l'entrée « Couper / Réactiver » (vide si aucun).
    pub fn update(&mut self, state: MicState, tooltip: &str, noise_on: bool, key: &str) {
        if self.state != Some(state) {
            let index = match state {
                MicState::Live => 0,
                MicState::Muted => 1,
                MicState::Missing => 2,
            };
            let _ = self.icon.set_icon(Some(self.icons[index].clone()));
            self.toggle.set_enabled(state != MicState::Missing);
            self.state = Some(state);
        }
        let action = if state == MicState::Muted { "Réactiver le micro" } else { "Couper le micro" };
        // Une tabulation aligne le raccourci à droite dans les menus Windows.
        self.toggle.set_text(if key.is_empty() { action.to_string() } else { format!("{action}\t{key}") });
        let _ = self.icon.set_tooltip(Some(tooltip));
        self.noise.set_checked(noise_on);
    }
}
