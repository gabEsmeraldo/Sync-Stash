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

/// A simple stacked-crate glyph drawn at runtime, so no asset is needed.
fn icon() -> Icon {
    const N: u32 = 32;
    let mut rgba = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let in_box = |y0: u32, y1: u32| y >= y0 && y < y1 && x >= 4 && x < 28;
            let on = in_box(5, 12) || in_box(14, 21) || in_box(23, 30);
            if on {
                let i = ((y * N + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, N, N).expect("icon")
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
