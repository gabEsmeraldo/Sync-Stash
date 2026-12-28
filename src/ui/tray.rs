//! Menu-bar / system-tray icon.

use anyhow::Result;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::i18n::t;

pub enum TrayAction {
    Open,
    Sync,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    status: MenuItem,
    open_id: tray_icon::menu::MenuId,
    sync_id: tray_icon::menu::MenuId,
    quit_id: tray_icon::menu::MenuId,
}

/// macOS gets a monochrome glyph that it tints as a template. Elsewhere the
/// taskbar can be light or dark, so use the coloured app icon.
fn icon() -> Icon {
    #[cfg(target_os = "macos")]
    let img = image::load_from_memory(include_bytes!("../../assets/tray.png")).expect("tray icon");
    #[cfg(not(target_os = "macos"))]
    let img = image::load_from_memory(include_bytes!("../../assets/icon-256.png"))
        .expect("tray icon")
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3);
    let img = img.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).expect("icon")
}

impl Tray {
    pub fn new() -> Result<Self> {
        let status = MenuItem::new(t("sync.idle"), false, None);
        let sync = MenuItem::new(t("sync.now"), true, None);
        let open = MenuItem::new(t("tray.open"), true, None);
        let quit = MenuItem::new(t("tray.quit"), true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &sync,
            &open,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Stash");
        // Template icons (auto light/dark) only exist on macOS.
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon());
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon());
        let icon = builder.build()?;
        Ok(Self {
            _icon: icon,
            status,
            open_id: open.id().clone(),
            sync_id: sync.id().clone(),
            quit_id: quit.id().clone(),
        })
    }

    pub fn set_status(&self, text: &str) {
        if self.status.text() != text {
            self.status.set_text(text);
        }
    }

    pub fn poll(&self) -> Option<TrayAction> {
        let ev = MenuEvent::receiver().try_recv().ok()?;
        if ev.id == self.open_id {
            Some(TrayAction::Open)
        } else if ev.id == self.sync_id {
            Some(TrayAction::Sync)
        } else if ev.id == self.quit_id {
            Some(TrayAction::Quit)
        } else {
            None
        }
    }
}
