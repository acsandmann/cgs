//! Controls that follow an app's updates.
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use objc2::rc::Retained;
use objc2::{Message, sel};
use objc2_app_kit::{
    NSAccessibility, NSColor, NSFont, NSFontWeightMedium, NSMenuItem, NSView,
};
use objc2_foundation::{NSObjectProtocol, NSString};

use crate::ui::Ui;
use crate::ui::app::Application;
use crate::ui::controls::Button;
use crate::ui::feedback::ProgressIndicator;
use crate::ui::image::{ImageView, Symbol};
use crate::ui::layout::{GroupBox, HStack, Spacer, VStack};
use crate::ui::menu::{Menu, MenuItem};
use crate::ui::style::Color;
use crate::ui::text::{Caption, Label};
use crate::ui::view::{NativeControl, NativeView};
use crate::updates::{App, Operation, Progress, Status, Updates};

type Report = Box<dyn Fn(Status)>;

/// One card that follows an update from the check to the restart.
pub struct UpdateCard {
    root: GroupBox,
    app: App,
    /// Runs an operation, then reports on the main thread.
    perform: Box<dyn Fn(Operation, Report)>,
    icon: ImageView,
    spinner: ProgressIndicator,
    title: Label,
    detail: Caption,
    bar: Rc<ProgressIndicator>,
    notes: Button,
    button: Button,
    /// Whether Homebrew can install the release, rather than the user.
    installable: Cell<bool>,
    /// What the button does next, and the release its notes describe.
    next: RefCell<Operation>,
    version: RefCell<Option<String>>,
}

impl UpdateCard {
    /// `perform` runs an operation, usually with [`Updates::start`], and reports each status on
    /// the main thread. The card may close before then.
    pub fn new(
        ui: &Ui,
        updates: &Updates,
        perform: impl Fn(Operation, Report) + 'static,
    ) -> Rc<Self> {
        let card = Rc::new_cyclic(|weak: &Weak<Self>| {
            let (act, open) = (weak.clone(), weak.clone());
            let icon = ImageView::symbol(ui, "arrow.triangle.2.circlepath").unwrap();
            let spinner = ProgressIndicator::new(ui);
            for view in [icon.ns_view(), spinner.ns_view()] {
                view.setAccessibilityElement(false);
                view.widthAnchor().constraintEqualToConstant(20.0).setActive(true);
                view.heightAnchor().constraintEqualToConstant(20.0).setActive(true);
            }
            let weight = unsafe { NSFontWeightMedium };
            let title = Label::new(ui, "")
                .font(&NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), weight))
                .wrapping();
            title.accessibility_label("Update status");
            let detail = Caption::new(ui, "");
            let bar = Rc::new(ProgressIndicator::bar(ui));
            bar.accessibility_label("Update progress");
            let notes = Button::new(ui, "What’s New").borderless().on_click(move || {
                if let Some(card) = open.upgrade() {
                    card.open_release_page();
                }
            });
            let button = Button::new(ui, "").push().on_click(move || {
                if let Some(card) = act.upgrade() {
                    card.act();
                }
            });

            let text = VStack::new(ui)
                .spacing(2.0)
                .push(title.ns_view().retain())
                .push(detail.ns_view().retain());
            let row = HStack::new(ui)
                .spacing(10.0)
                .push(icon.ns_view().retain())
                .push(spinner.ns_view().retain())
                .push(text)
                .push(Spacer::new(ui))
                .push(notes.ns_view().retain())
                .push(button.ns_view().retain());
            row.min_height(34.0);
            let content = VStack::new(ui).spacing(10.0).push(row).push(bar.clone());
            Self {
                root: GroupBox::new(ui, content),
                app: *updates.app(),
                perform: Box::new(perform),
                icon,
                spinner,
                title,
                detail,
                bar,
                notes,
                button,
                installable: Cell::new(false),
                next: RefCell::new(Operation::Check),
                version: RefCell::new(None),
            }
        });
        card.show(updates.ready());
        card
    }

    fn open_release_page(&self) {
        if let Some(version) = &*self.version.borrow() {
            Application::open(&self.app.release_page(version));
        }
    }

    fn act(self: &Rc<Self>) {
        let operation = self.next.borrow().clone();
        if matches!(operation, Operation::Install(_)) && !self.installable.get() {
            return self.open_release_page();
        }
        self.button.set_enabled(false);
        // Pending work must never retain a closed card.
        let card = Rc::downgrade(self);
        (self.perform)(
            operation,
            Box::new(move |status| {
                if let Some(card) = card.upgrade() {
                    card.show(Some(status));
                }
            }),
        );
    }

    /// `None` before the first check, which only the button starts.
    fn show(&self, status: Option<Status>) {
        let App { name, version: running, .. } = self.app;
        let busy = status.as_ref().is_some_and(Status::is_busy);
        let mut progress = None;
        let mut version = None;
        let mut button = "Check for Updates…".to_owned();
        let mut prominent = false;
        let (symbol, color, title, detail) = match status {
            None => (
                "arrow.triangle.2.circlepath",
                Color::secondary_label(),
                format!("{name} {running}"),
                "Not checked for updates yet.".to_owned(),
            ),
            Some(Status::Checking) => (
                "arrow.triangle.2.circlepath",
                Color::secondary_label(),
                "Checking for updates…".to_owned(),
                "Looking for a newer release.".to_owned(),
            ),
            Some(Status::Current) => {
                *self.next.borrow_mut() = Operation::Check;
                (
                    "checkmark.circle.fill",
                    NSColor::systemGreenColor(),
                    format!("{name} is up to date"),
                    format!("{running} is the latest version."),
                )
            }
            Some(Status::Available { release, installable }) => {
                prominent = true;
                let detail = if installable {
                    button = "Update".into();
                    format!("You have {running}.")
                } else {
                    button = "View Release".into();
                    format!("{name} can only update itself when installed with Homebrew.")
                };
                let title = format!("{name} {} is available", release.version);
                version = Some(release.version.clone());
                self.installable.set(installable);
                *self.next.borrow_mut() = Operation::Install(release);
                ("arrow.down.circle.fill", Color::control_accent(), title, detail)
            }
            Some(Status::Updating(release, step)) => {
                let (value, detail) = match step {
                    Progress::Preparing => (None, "Preparing…".to_owned()),
                    Progress::Downloading(value) => {
                        (Some(value), format!("Downloading… {}%", (value * 100.0).round()))
                    }
                    Progress::Installing => (None, "Installing…".to_owned()),
                };
                progress = Some(value);
                (
                    "arrow.down.circle.fill",
                    Color::control_accent(),
                    format!("Updating to {name} {release}"),
                    detail,
                )
            }
            Some(Status::Ready { version: ready, can_restart }) => {
                let title = format!("{name} {ready} is ready");
                let detail = if can_restart {
                    prominent = true;
                    button = format!("Restart {name}");
                    *self.next.borrow_mut() = Operation::Restart;
                    "Restart to finish updating.".to_owned()
                } else {
                    *self.next.borrow_mut() = Operation::Check;
                    format!("Quit and reopen {name} to finish updating.")
                };
                version = Some(ready);
                self.installable.set(true);
                (
                    "checkmark.circle.fill",
                    NSColor::systemGreenColor(),
                    title,
                    detail,
                )
            }
            Some(Status::Restarting) => (
                "arrow.triangle.2.circlepath",
                Color::secondary_label(),
                format!("Restarting {name}…"),
                format!("This window closes when {name} restarts."),
            ),
            Some(Status::Failed(error)) => {
                button = "Try Again".into();
                let title = match &*self.next.borrow() {
                    Operation::Check => "Couldn’t check for updates".to_owned(),
                    Operation::Restart => format!("Couldn’t restart {name}"),
                    _ => format!("Couldn’t update {name}"),
                };
                (
                    "exclamationmark.triangle.fill",
                    NSColor::systemOrangeColor(),
                    title,
                    error,
                )
            }
        };
        self.title.set_text(&title);
        self.detail.set_text(&detail);
        // The bar already shows an update's activity.
        let spinning = busy && progress.is_none();
        self.icon.ns_image_view().setImage(Symbol::named(symbol).as_deref());
        self.icon.ns_image_view().setContentTintColor(Some(&color));
        self.icon.set_hidden(spinning);
        self.spinner.set_hidden(!spinning);
        self.bar.set_hidden(progress.is_none());
        match progress {
            Some(Some(value)) => self.bar.fraction(value),
            Some(None) => self.bar.indeterminate(),
            None => self.bar.stop(),
        }
        match spinning {
            true => self.spinner.start(),
            false => self.spinner.stop(),
        }
        // The button already opens a release that Homebrew cannot install.
        self.notes.set_hidden(version.is_none() || !self.installable.get());
        *self.version.borrow_mut() = version;
        self.button.set_title(&button);
        self.button.accessibility_label(&button);
        self.button.set_enabled(!busy);
        self.button.set_hidden(progress.is_some());
        let color = prominent.then(Color::control_accent);
        self.button.ns_button().setBezelColor(color.as_deref());
    }
}
impl NativeView for UpdateCard {
    fn ns_view(&self) -> &NSView { self.root.ns_view() }
}

/// A menu item, with a separator below it, shown while an update needs the user.
pub struct UpdateItem {
    updates: &'static Updates,
    item: Retained<NSMenuItem>,
    separator: Retained<NSMenuItem>,
    /// Downloaded, but not installed. Installed ones are read from Homebrew on each refresh, so
    /// an upgrade run elsewhere shows up too.
    waiting: RefCell<Option<Status>>,
}

impl UpdateItem {
    /// Adds the item to the end of `menu`. Refresh it when the menu opens.
    pub fn new(
        ui: &Ui,
        menu: &Menu,
        updates: &'static Updates,
        mut proceed: impl FnMut() + 'static,
    ) -> Self {
        let item = MenuItem::new(ui, "").on_click(move || proceed());
        let native = item.ns_menu_item().retain();
        menu.add(item);
        let separator = NSMenuItem::separatorItem(ui.mtm());
        menu.ns_menu().addItem(&separator);
        let this = Self {
            updates,
            item: native,
            separator,
            waiting: RefCell::new(None),
        };
        this.refresh();
        this
    }

    /// Offer an update that is waiting to be installed.
    pub fn set(&self, waiting: Option<Status>) {
        *self.waiting.borrow_mut() = waiting;
        self.refresh();
    }

    /// Returns the symbol that stands for the update, to repeat on a status item.
    pub fn refresh(&self) -> Option<&'static str> {
        const INSTALL: &str = "arrow.down.circle.fill";
        const RESTART: &str = "arrow.clockwise.circle.fill";
        let name = self.updates.app().name;
        let status = self.updates.ready().or_else(|| self.waiting.borrow().clone());
        let notice = match status {
            Some(Status::Ready { version, can_restart: true }) => {
                let detail = format!("{name} {version} is installed");
                Some((RESTART, "Restart to Update", detail, true))
            }
            Some(Status::Ready { version, .. }) => {
                let detail = format!("Quit and reopen {name} to use {version}");
                Some((RESTART, "Update Installed", detail, false))
            }
            Some(Status::Available { release, .. }) => {
                let detail = format!("{name} {} is downloaded", release.version);
                Some((INSTALL, "Install Update", detail, true))
            }
            Some(Status::Updating(version, _)) => {
                Some((INSTALL, "Installing Update…", format!("{name} {version}"), false))
            }
            Some(Status::Failed(error)) => {
                Some(("exclamationmark.circle.fill", "Couldn’t Install Update", error, true))
            }
            _ => None,
        };
        self.item.setHidden(notice.is_none());
        self.separator.setHidden(notice.is_none());
        let (symbol, title, detail, enabled) = notice?;
        self.item.setImage(Symbol::named(symbol).as_deref());
        self.item.setTitle(&NSString::from_str(title));
        self.item.setEnabled(enabled);
        // Subtitles arrived in macOS 14.4.
        if self.item.respondsToSelector(sel!(setSubtitle:)) {
            self.item.setSubtitle(Some(&NSString::from_str(&detail)));
        }
        Some(symbol)
    }
}
