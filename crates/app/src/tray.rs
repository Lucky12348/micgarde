//! Notification area icon and its quick menu.

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::i18n::tr;
use crate::icon::{self, MicState};
use crate::settings::Language;

pub const MENU_OPEN: &str = "open";
pub const MENU_TOGGLE: &str = "toggle";
pub const MENU_NOISE: &str = "noise";
pub const MENU_QUIT: &str = "quit";

pub struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    quit: MenuItem,
    toggle: MenuItem,
    noise: CheckMenuItem,
    icons: [Icon; 3],
    state: Option<MicState>,
    lang: Language,
}

fn make_icon(state: MicState) -> Icon {
    Icon::from_rgba(icon::render(32, state), 32, 32).expect("valid icon")
}

impl Tray {
    /// `on_click`: left click (toggles the mic); `on_menu`: chosen entry. Called from
    /// any thread: they must only post to the UI thread.
    pub fn new(on_click: fn(), on_menu: fn(&str)) -> Result<Tray, String> {
        let lang = Language::English;
        let open = MenuItem::with_id(MENU_OPEN, tr(lang, "Open MicGarde"), true, None);
        let toggle = MenuItem::with_id(MENU_TOGGLE, tr(lang, "Mute mic"), true, None);
        let noise = CheckMenuItem::with_id(MENU_NOISE, tr(lang, "Noise reduction"), true, true, None);
        let quit = MenuItem::with_id(MENU_QUIT, tr(lang, "Quit"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &toggle, &noise, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                on_click(); // a double click sends two single clicks first: no dedicated action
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
        Ok(Tray { icon, open, quit, toggle, noise, icons, state: None, lang })
    }

    /// Menu language (applied immediately).
    pub fn set_language(&mut self, lang: Language) {
        self.lang = lang;
        self.open.set_text(tr(lang, "Open MicGarde"));
        self.noise.set_text(tr(lang, "Noise reduction"));
        self.quit.set_text(tr(lang, "Quit"));
    }

    /// `key`: shortcut shown on the right of the "Mute / Unmute" entry (empty if none).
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
        let action = tr(self.lang, if state == MicState::Muted { "Unmute mic" } else { "Mute mic" });
        // A tab right-aligns the shortcut in Windows menus.
        self.toggle.set_text(if key.is_empty() { action.to_string() } else { format!("{action}\t{key}") });
        let _ = self.icon.set_tooltip(Some(tooltip));
        self.noise.set_checked(noise_on);
    }
}
