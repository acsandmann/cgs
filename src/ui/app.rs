use std::cell::RefCell;
use std::collections::VecDeque;

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSPasteboard,
    NSPasteboardTypeString, NSWorkspace,
};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::ui::Ui;
use crate::ui::image::Image;

pub struct Application(Retained<NSApplication>);
impl Application {
    pub fn shared(ui: &Ui) -> Self { Self(NSApplication::sharedApplication(ui.mtm())) }

    pub fn ns_application(&self) -> &NSApplication { &self.0 }

    pub fn activate(&self) { self.0.activate(); }

    pub fn hide(&self) { self.0.hide(None); }

    pub fn is_active(&self) -> bool { self.0.isActive() }

    pub fn icon(&self) -> Option<Image> { self.0.applicationIconImage() }

    /// The Finder icon of an installed application.
    pub fn icon_for_bundle(bundle_id: &str) -> Option<Image> {
        let workspace = NSWorkspace::sharedWorkspace();
        let url =
            workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
        Some(workspace.iconForFile(&*url.path()?))
    }

    /// Open a URL (`https://…`) or file path with its default application.
    pub fn open(target: &str) -> bool {
        let Some(url) = Self::url(target) else {
            return false;
        };
        NSWorkspace::sharedWorkspace().openURL(&url)
    }

    /// Select a file in a Finder window.
    pub fn reveal(path: &str) {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    }

    fn url(target: &str) -> Option<Retained<NSURL>> {
        if target.contains("://") {
            NSURL::URLWithString(&NSString::from_str(target))
        } else {
            Some(NSURL::fileURLWithPath(&NSString::from_str(target)))
        }
    }

    /// Whether the event being handled is part of a left-button press or drag.
    pub fn is_mouse_dragging(&self) -> bool {
        self.0.currentEvent().is_some_and(|event| {
            matches!(
                event.r#type(),
                NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown
            )
        })
    }

    /// Ensure File › Close Window (⌘W) exists; its nil target follows the key window's
    /// responder chain, so accessory apps' windows close like standard ones.
    pub fn install_close_window_command(&self) {
        let mtm = self.0.mtm();
        let action = objc2::sel!(performClose:);
        let main = self.0.mainMenu().unwrap_or_else(|| NSMenu::new(mtm));
        let installed = main.itemArray().iter().filter_map(|item| item.submenu()).any(|menu| {
            menu.itemArray().iter().any(|item| {
                item.keyEquivalent().to_string() == "w"
                    && item.keyEquivalentModifierMask() == NSEventModifierFlags::Command
                    && item.action() == Some(action)
                    && item.target().is_none()
            })
        });
        if installed {
            return;
        }
        let item = |title: &str, action, key: &str| unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                action,
                &NSString::from_str(key),
            )
        };
        let command = item("Close Window", Some(action), "w");
        command.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        let file = main
            .itemArray()
            .iter()
            .find(|item| item.title().to_string() == "File")
            .and_then(|item| item.submenu())
            .unwrap_or_else(|| {
                let menu = NSMenu::new(mtm);
                let file = item("File", None, "");
                file.setSubmenu(Some(&menu));
                main.addItem(&file);
                menu
            });
        file.addItem(&command);
        self.0.setMainMenu(Some(&main));
    }
}

pub struct Clipboard;
impl Clipboard {
    pub fn set_text(ui: &Ui, text: &str) -> bool {
        let _ = ui;
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
    }

    pub fn text(ui: &Ui) -> Option<String> {
        let _ = ui;
        NSPasteboard::generalPasteboard()
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|s| s.to_string())
    }
}

/// Main-thread cache for application icons used by views. Treat returned images
/// as read-only and clear the cache when the installed application inventory changes.
#[derive(Default)]
pub struct ApplicationIcons(RefCell<VecDeque<(String, Option<Image>)>>);

impl ApplicationIcons {
    pub fn get(&self, bundle_id: &str) -> Option<Image> {
        const CAPACITY: usize = 64;
        {
            let mut entries = self.0.borrow_mut();
            if let Some(index) = entries.iter().position(|(key, _)| key == bundle_id) {
                let entry = entries.remove(index).unwrap();
                let icon = entry.1.clone();
                entries.push_back(entry);
                return icon;
            }
        }
        let icon = Application::icon_for_bundle(bundle_id);
        let mut entries = self.0.borrow_mut();
        if entries.len() == CAPACITY {
            entries.pop_front();
        }
        entries.push_back((bundle_id.to_owned(), icon.clone()));
        icon
    }

    pub fn clear(&self) { self.0.borrow_mut().clear(); }
}
