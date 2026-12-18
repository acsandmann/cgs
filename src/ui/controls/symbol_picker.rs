//! A searchable SF Symbol popover. Only visible rows create AppKit images.
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::LazyLock;

use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, Message};
use objc2_app_kit::{
    NSBox, NSButton, NSCellImagePosition, NSColor, NSControl, NSLineBreakMode, NSTableViewStyle,
    NSView,
};
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};

use crate::ui::Ui;
use crate::ui::collection::Table;
use crate::ui::controls::{Button, Popup};
use crate::ui::image::Symbol;
use crate::ui::input::SearchField;
use crate::ui::layout::{GroupBox, HStack, VStack, uniform_insets};
use crate::ui::text::Caption;
use crate::ui::view::{HoverHighlight, NativeControl, NativeView, WeakView};
use crate::ui::window::Popover;

const COLUMNS: usize = 8;
const COMMON: &[&str] = &[
    "terminal",
    "chevron.left.forwardslash.chevron.right",
    "globe",
    "book",
    "envelope",
    "bubble.left.and.bubble.right",
    "music.note",
    "play.rectangle",
    "house",
    "briefcase",
    "folder",
    "doc.text",
    "pencil",
    "paintbrush",
    "photo",
    "camera",
    "calendar",
    "clock",
    "checklist",
    "chart.bar",
    "person.2",
    "gamecontroller",
    "headphones",
    "moon",
    "star",
    "heart",
    "bolt",
    "lightbulb",
    "hammer",
    "gearshape",
    "desktopcomputer",
    "laptopcomputer",
    "cloud",
    "sun.max",
    "mountain.2",
    "leaf",
    "pawprint",
    "bicycle",
    "car",
    "airplane",
    "paperplane",
    "map",
    "cart",
    "creditcard",
    "lock",
    "key",
    "flag",
    "bookmark",
];
const GROUPS: &[(&str, &str)] = &[
    ("All Symbols", "all"),
    ("Communication", "communication"),
    ("Devices", "devices"),
    ("Objects & Tools", "objectsandtools"),
    ("People", "human"),
    ("Nature", "nature"),
    ("Weather", "weather"),
    ("Media", "media"),
    ("Gaming", "gaming"),
    ("Home", "home"),
    ("Editing", "editing"),
    ("Text", "textformatting"),
    ("Keyboard", "keyboard"),
    ("Time", "time"),
    ("Travel", "transportation"),
    ("Shapes", "shapes"),
    ("Arrows", "arrows"),
    ("Numbers", "indices"),
    ("Math", "math"),
];

struct Entry {
    name: String,
    groups: u32,
}

// CoreGlyphs is an implementation detail of macOS. Keep common choices and direct
// lookup working even if a system version omits or changes these catalogs.
#[allow(deprecated)]
fn catalog() -> Vec<Entry> {
    let path = |file: &str| {
        NSString::from_str(&format!(
            "/System/Library/CoreServices/CoreGlyphs.bundle/Contents/Resources/{file}.plist"
        ))
    };
    // Property-list dictionaries have string keys. Check the value types at runtime.
    let categories = unsafe {
        NSDictionary::<NSString, AnyObject>::dictionaryWithContentsOfFile(&path(
            "symbol_categories",
        ))
    };
    let names = unsafe {
        NSArray::<AnyObject>::arrayWithContentsOfURL_error(&NSURL::fileURLWithPath(&path(
            "symbol_order",
        )))
    };
    let mut entries = Vec::new();
    let mut add = |name: &NSString, title: String| {
        let mut groups = 0;
        if let Some(tags) = categories.as_ref().and_then(|d| d.objectForKey(name))
            && let Some(tags) = tags.downcast_ref::<NSArray>()
        {
            for tag in tags.iter() {
                if let Some(key) = tag.downcast_ref::<NSString>().map(ToString::to_string)
                    && let Some(index) = GROUPS.iter().position(|(_, id)| *id == key.as_str())
                {
                    groups |= 1 << index;
                }
            }
        }
        entries.push(Entry { name: title, groups });
    };
    for name in COMMON {
        add(&NSString::from_str(name), (*name).into());
    }
    if let Ok(names) = names {
        for item in names.iter() {
            let Some(name) = item.downcast_ref::<NSString>() else {
                continue;
            };
            let title = name.to_string();
            if !COMMON.contains(&title.as_str()) {
                add(name, title);
            }
        }
    }
    entries
}

static CATALOG: LazyLock<Vec<Entry>> = LazyLock::new(catalog);

// Borrow catalog strings across searches. An exact match can also be a valid alias
// that AppKit recognizes even when it is absent from the catalog.
fn matches<'a>(entries: &'a [Entry], query: &str, group: usize) -> Vec<Cow<'a, str>> {
    let query = query.trim().to_lowercase();
    let words: Vec<_> = query.split([' ', '.']).filter(|s| !s.is_empty()).collect();
    let mut names = Vec::new();
    let exact = group == 0 && !query.is_empty() && Symbol::named(&query).is_some();
    if exact {
        names.push(Cow::Owned(query.clone()));
    }
    for entry in entries {
        if (group == 0 || entry.groups & (1 << group) != 0)
            && (!exact || entry.name != query)
            && words.iter().all(|word| entry.name.contains(word))
        {
            names.push(Cow::Borrowed(entry.name.as_str()));
        }
    }
    names
}

type Choose = Rc<dyn Fn(String)>;

fn browser(ui: Ui, current: &str, reset: &str, choose: Choose) -> (Rc<Popover>, Rc<SearchField>) {
    let owner = Rc::new(RefCell::new(Weak::<Popover>::new()));
    let dismiss = owner.clone();
    let select = move |name: String| {
        if let Some(popover) = dismiss.borrow().upgrade() {
            popover.close();
        }
        choose(name);
    };
    let pick = select.clone();
    let current = current.to_owned();
    let grid = Rc::new(
        Table::new(&ui).column("symbols", "", 328.0).selectable(|_| false).cells(
            move |names: &Vec<Cow<'static, str>>, _| {
                let mut row = HStack::new(&ui).spacing(4.0);
                for name in names {
                    let Some(image) = Symbol::named(name) else { continue };
                    let value = name.clone();
                    let click = pick.clone();
                    let button = Button::new(&ui, "").push();
                    let native = button.ns_button();
                    native.setImage(Some(&image));
                    native.setImagePosition(NSCellImagePosition::ImageOnly);
                    button.width(36.0);
                    button.height(36.0);
                    button.tooltip(name);
                    button.accessibility_label(name);
                    native.setBordered(false);
                    HoverHighlight::install(native, uniform_insets(1.0));
                    if *name == current {
                        native.setContentTintColor(Some(&NSColor::controlAccentColor()));
                        for view in native.subviews() {
                            if let Some(highlight) = view.downcast_ref::<HoverHighlight>() {
                                highlight.select(true);
                            }
                        }
                    }
                    row = row.push(button.on_click(move || click(value.to_string())));
                }
                Box::new(row.spacer(&ui))
            },
        ),
    );
    grid.ns_table_view().setHeaderView(None);
    grid.ns_table_view().setStyle(NSTableViewStyle::Plain);
    grid.ns_table_view().setRowHeight(40.0);
    grid.ns_scroll_view().setDrawsBackground(false);
    grid.height(252.0);
    let count = Rc::new(Caption::single_line(&ui, ""));
    let status = count.clone();
    let refresh = {
        let grid = grid.clone();
        move |query: &str, group| {
            let names = matches(&CATALOG, query, group);
            status.set_text(&match names.len() {
                0 => "No matching symbols".into(),
                1 => "1 symbol".into(),
                n => format!("{n} symbols"),
            });
            grid.set_rows(names.chunks(COLUMNS).map(<[_]>::to_vec).collect());
            if !names.is_empty() {
                grid.scroll_to(0);
            }
        }
    };
    refresh("", 0);
    let group = Rc::new(Cell::new(0));
    let filter = group.clone();
    let update = refresh.clone();
    let search = Rc::new(
        SearchField::new(&ui)
            .placeholder("Search symbols")
            .on_change(move |q| update(&q, filter.get())),
    );
    search.accessibility_label("Search symbols");
    let field = search.clone();
    let mut content =
        VStack::new(&ui).spacing(10.0).insets(uniform_insets(14.0)).push(search.clone());
    if CATALOG.iter().any(|entry| entry.groups != 0) {
        let groups = Popup::new(&ui)
            .settings_style()
            .items(GROUPS.iter().map(|(title, _)| *title))
            .on_change(move |index| {
                group.set(index);
                refresh(&field.get_value(), index);
            });
        groups.accessibility_label("Symbol category");
        content = content.push(groups);
    }
    let footer = HStack::new(&ui)
        .push(count)
        .spacer(&ui)
        .push(Button::new(&ui, reset).accessory().on_click(move || select(String::new())));
    let content = content.push(grid).push(footer);
    content.width(370.0);
    let popover = Rc::new(Popover::new(&ui, content));
    *owner.borrow_mut() = Rc::downgrade(&popover);
    (popover, search)
}

/// A button that opens an SF Symbol browser with search, categories and a reset action.
/// Selection is represented by the system symbol name. Clearing the selection emits None.
pub struct SymbolPicker {
    button: Button,
    field: GroupBox,
    value: Rc<RefCell<String>>,
    reset: Rc<RefCell<String>>,
}

impl SymbolPicker {
    pub fn new(ui: &Ui) -> Self {
        let button = Button::new(ui, "Choose Symbol…").push();
        let native = button.ns_button();
        native.setBordered(false);
        native.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        native.setImageHugsTitle(true);
        native.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        HoverHighlight::install(native, uniform_insets(0.0));
        let field = GroupBox::with_insets(ui, button.ns_view().retain(), uniform_insets(0.0));
        let surface = field.ns_view().downcast_ref::<NSBox>().unwrap();
        surface.setCornerRadius(7.0);
        surface.setFillColor(&NSColor::quaternarySystemFillColor());
        field.width(160.0);
        field.height(26.0);
        Self {
            button,
            field,
            value: Rc::default(),
            reset: Rc::new(RefCell::new("Clear".into())),
        }
    }

    pub fn reset_title(self, title: &str) -> Self {
        self.reset.replace(title.into());
        self
    }

    pub fn on_change(mut self, change: impl Fn(Option<String>) + 'static) -> Self {
        let anchor = WeakView::new(&self.field);
        let value = self.value.clone();
        let reset = self.reset.clone();
        let current = value.clone();
        let button = objc2::rc::Weak::new(self.button.ns_button());
        let surface = WeakView::new(&self.field);
        let choose: Choose = Rc::new(move |name| {
            if let (Some(button), Some(field)) = (button.load(), surface.load()) {
                display(&button, &field, &name);
            }
            current.replace(name.clone());
            change((!name.is_empty()).then_some(name));
        });
        let mut active = None;
        self.button = self.button.on_click(move || {
            let Some(view) = anchor.load() else { return };
            let ui = Ui::new(view.mtm());
            let (popover, search) = browser(ui, &value.borrow(), &reset.borrow(), choose.clone());
            popover.show(&view);
            search.focus();
            active.replace(popover);
        });
        self
    }

    /// Update the selection without notifying the change handler.
    pub fn set_value(&self, name: Option<&str>) {
        let name = name.unwrap_or_default();
        if *self.value.borrow() != name {
            self.value.replace(name.to_owned());
            display(self.ns_button(), self.ns_view(), name);
        }
    }

    pub fn ns_button(&self) -> &NSButton { self.button.ns_button() }
}

fn display(button: &NSButton, field: &NSView, name: &str) {
    let fill = if name.is_empty() {
        NSColor::quaternarySystemFillColor()
    } else {
        NSColor::tertiarySystemFillColor()
    };
    field.downcast_ref::<NSBox>().unwrap().setFillColor(&fill);
    button.setToolTip((!name.is_empty()).then(|| NSString::from_str(name)).as_deref());
    button.setTitle(&NSString::from_str(if name.is_empty() {
        "Choose Symbol…"
    } else {
        name
    }));
    let image = Symbol::named(name);
    button.setImage(image.as_deref());
    button.setImagePosition(if image.is_some() {
        NSCellImagePosition::ImageLeading
    } else {
        NSCellImagePosition::NoImage
    });
}

impl NativeView for SymbolPicker {
    fn ns_view(&self) -> &NSView { self.field.ns_view() }

    fn accessibility_label(&self, label: &str) { self.button.accessibility_label(label); }
}
impl NativeControl for SymbolPicker {
    fn ns_control(&self) -> &NSControl { self.button.ns_control() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_handles_names_categories_and_missing_catalogs() {
        let entries = [
            Entry {
                name: "book.fill".into(),
                groups: 2,
            },
            Entry { name: "book".into(), groups: 2 },
            Entry {
                name: "terminal".into(),
                groups: 4,
            },
        ];
        assert_eq!(matches(&entries, " BOOK ", 0), ["book", "book.fill"]);
        assert_eq!(matches(&entries, "fill book", 0), ["book.fill"]);
        assert_eq!(matches(&entries, "", 2), ["terminal"]);
        assert!(matches(&entries, "terminal", 1).is_empty());
        assert!(matches(&entries, "missing.symbol.test", 0).is_empty());
        assert_eq!(matches(&[], "terminal", 0), ["terminal"]);
    }
}
