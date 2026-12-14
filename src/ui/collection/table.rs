use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::rc::Rc;

use objc2::rc::{Retained, Weak};
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSIndexSet, NSString};

use super::bridge::{CollectionBridge, CollectionCell, Selection, drag_type};
use crate::ui::Ui;
use crate::ui::bridge::ActionTarget;
use crate::ui::collection::SettingsList;
use crate::ui::controls::AddRemoveControl;
use crate::ui::layout::{ScrollView, VStack};
use crate::ui::text::Label;
use crate::ui::view::NativeView;

pub struct Table<T: 'static> {
    pub(super) native: Retained<NSTableView>,
    pub(super) scroll: ScrollView,
    pub(super) bridge: Retained<CollectionBridge>,
    pub(super) rows: Rc<RefCell<Vec<T>>>,
    pub(super) double: Retained<ActionTarget>,
    pub(super) menu: RefCell<Option<crate::ui::menu::Menu>>,
}
impl<T: 'static> Table<T> {
    pub fn new(ui: &Ui) -> Self {
        let native = NSTableView::new(ui.mtm());
        native.setAllowsEmptySelection(true);
        native.setAllowsMultipleSelection(false);
        native.setUsesAutomaticRowHeights(false);
        native.setStyle(NSTableViewStyle::Inset);
        native.setRowSizeStyle(NSTableViewRowSizeStyle::Custom);
        native.setColumnAutoresizingStyle(
            NSTableViewColumnAutoresizingStyle::LastColumnOnlyAutoresizingStyle,
        );
        let rows = Rc::new(RefCell::new(Vec::new()));
        let r = rows.clone();
        let ui_copy = *ui;
        let bridge = CollectionBridge::new(
            ui,
            move || r.borrow().len(),
            move |_, _| Box::new(Label::new(&ui_copy, "")),
        );
        unsafe {
            native.setDataSource(Some(ProtocolObject::from_ref(&*bridge)));
            native.setDelegate(Some(ProtocolObject::from_ref(&*bridge)));
        }
        let double = ActionTarget::new(ui);
        unsafe {
            native.setTarget(Some(&double));
            native.setDoubleAction(Some(objc2::sel!(invoke:)));
        }
        let view: Retained<NSView> = native.clone().into_super().into_super();
        let scroll = ScrollView::new(ui, view);
        scroll.ns_scroll_view().setDrawsBackground(true);
        scroll.ns_scroll_view().setBorderType(NSBorderType::NoBorder);
        {
            let r = rows.clone();
            *bridge.ivars().reorder.borrow_mut() = Some(Box::new(move |from, to| {
                let value = r.borrow_mut().remove(from);
                r.borrow_mut().insert(to, value);
            }));
            Self {
                native,
                scroll,
                bridge,
                rows,
                double,
                menu: RefCell::new(None),
            }
        }
    }

    /// Replace only the differing span, preserving unrelated mounted editors.
    pub fn reconcile_rows(&self, rows: Vec<T>)
    where T: PartialEq {
        let (prefix, old_end, new_end) = {
            let old = self.rows.borrow();
            let prefix = old.iter().zip(&rows).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(rows[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (prefix, old.len() - suffix, rows.len() - suffix)
        };
        if prefix == old_end && prefix == new_end {
            return;
        }
        self.replace_span(rows, prefix..old_end, prefix..new_end);
    }

    /// Reconcile unique row identities and preserve the selected identity.
    /// Multi-span structural changes fall back to a native reload. Use stable keys
    /// independent of display labels, and a reusable cell factory for recycled content.
    pub fn set_keyed_rows<K: Eq + Hash>(
        &self,
        rows: Vec<T>,
        key: impl Fn(&T) -> K,
    )
    where T: PartialEq {
        let old = self.rows.borrow();
        let old_keys: Vec<_> = old.iter().map(&key).collect();
        let new_keys: Vec<_> = rows.iter().map(&key).collect();
        if old_keys == new_keys && *old == rows {
            return;
        }
        let positions: HashMap<_, _> = old_keys.iter().enumerate().map(|(i, id)| (id, i)).collect();
        let next_positions: HashMap<_, _> =
            new_keys.iter().enumerate().map(|(i, id)| (id, i)).collect();
        let unique = positions.len() == old.len() && next_positions.len() == rows.len();
        let selected = unique.then(|| self.selection()).flatten()
            .and_then(|index| old_keys.get(index))
            .and_then(|id| next_positions.get(id).copied());
        let prefix = old_keys.iter().zip(&new_keys).take_while(|(a, b)| a == b).count();
        let suffix = old_keys[prefix..].iter().rev().zip(new_keys[prefix..].iter().rev())
            .take_while(|(a, b)| a == b).count();
        let old_end = old.len() - suffix;
        let new_end = rows.len() - suffix;
        let mut changed = Vec::new();
        if unique {
            changed.extend(new_keys.iter().zip(&rows).enumerate().filter_map(|(index, (id, row))| {
                let before = *positions.get(id)?;
                (&old[before] != row).then_some(index)
            }));
        }
        let moved = if old_keys.len() == new_keys.len() && old_end - prefix > 1 {
            if old_keys[prefix] == new_keys[old_end - 1]
                && old_keys[prefix + 1..old_end] == new_keys[prefix..old_end - 1]
            {
                Some((prefix, old_end - 1))
            } else if old_keys[old_end - 1] == new_keys[prefix]
                && old_keys[prefix..old_end - 1] == new_keys[prefix + 1..old_end]
            {
                Some((old_end - 1, prefix))
            } else {
                None
            }
        } else {
            None
        };
        drop(old);
        // Selection callbacks are suppressed for the batch and the final restoration.
        let _selection = self.bridge.ivars().selection.try_borrow_mut().ok();
        if !unique {
            self.set_rows(rows);
            return;
        }
        if prefix == old_end || prefix == new_end {
            self.replace_span(rows, prefix..old_end, prefix..new_end);
        } else if let Some((from, to)) = moved {
            let _ = self.native.numberOfRows();
            self.native.beginUpdates();
            *self.rows.borrow_mut() = rows;
            self.native.moveRowAtIndex_toIndex(from as isize, to as isize);
            self.native.endUpdates();
        } else {
            self.set_rows(rows);
            changed.clear();
        }
        if !changed.is_empty() {
            let indexes = objc2_foundation::NSMutableIndexSet::new();
            for row in changed {
                indexes.addIndex(row);
            }
            if self.bridge.ivars().row_height.borrow().is_some() {
                self.native.noteHeightOfRowsWithIndexesChanged(&indexes);
            }
            let columns = NSIndexSet::indexSetWithIndexesInRange(objc2_foundation::NSRange::new(
                0, self.native.numberOfColumns() as usize,
            ));
            self.native.reloadDataForRowIndexes_columnIndexes(&indexes, &columns);
        }
        self.set_selected(selected);
    }

    fn replace_span(&self, rows: Vec<T>, old: Range<usize>, new: Range<usize>) {
        if old.is_empty() && new.is_empty() {
            *self.rows.borrow_mut() = rows;
            return;
        }
        let _ = self.native.numberOfRows();
        self.native.beginUpdates();
        *self.rows.borrow_mut() = rows;
        if !old.is_empty() {
            self.native.removeRowsAtIndexes_withAnimation(
                &NSIndexSet::indexSetWithIndexesInRange(objc2_foundation::NSRange::new(old.start, old.len())),
                NSTableViewAnimationOptions::EffectNone,
            );
        }
        if !new.is_empty() {
            self.native.insertRowsAtIndexes_withAnimation(
                &NSIndexSet::indexSetWithIndexesInRange(objc2_foundation::NSRange::new(new.start, new.len())),
                NSTableViewAnimationOptions::EffectNone,
            );
        }
        self.native.endUpdates();
    }

    pub fn column(self, id: &str, title: &str, width: f64) -> Self {
        let column = NSTableColumn::initWithIdentifier(
            NSTableColumn::alloc(self.native.mtm()),
            &NSString::from_str(id),
        );
        column.setTitle(&NSString::from_str(title));
        if width > 0.0 {
            column.setWidth(width);
        }
        self.native.addTableColumn(&column);
        self
    }

    pub fn cells(self, mut f: impl FnMut(&T, usize) -> Box<dyn NativeView> + 'static) -> Self {
        self.cells_with_index(move |item, column, _| f(item, column))
    }

    pub fn cells_with_index(
        self,
        mut f: impl FnMut(&T, usize, usize) -> Box<dyn NativeView> + 'static,
    ) -> Self {
        let rows = self.rows.clone();
        *self.bridge.ivars().native_cell.borrow_mut() = None;
        *self.bridge.ivars().cell.borrow_mut() =
            Box::new(move |row, column| f(&rows.borrow()[row], column, row));
        self.bridge.reload(&self.native);
        self
    }

    /// Reuse cell content across rows of the same kind and column.
    /// Binding must reset item-specific presentation and update any callback target.
    pub fn reusable_cells<C: NativeView>(
        self,
        kind: impl Fn(&T, usize) -> usize + 'static,
        mut construct: impl FnMut(&Ui, usize, usize) -> C + 'static,
        mut bind: impl FnMut(&C, &T, usize, usize) + 'static,
    ) -> Self {
        static NEXT_FACTORY: AtomicUsize = AtomicUsize::new(0);
        let factory = NEXT_FACTORY.fetch_add(1, Ordering::Relaxed);
        let rows = self.rows.clone();
        let mut identifiers = HashMap::new();
        *self.bridge.ivars().native_cell.borrow_mut() = Some(Box::new(move |table, row, column| {
            let rows = rows.borrow();
            let item = &rows[row];
            let kind = kind(item, column);
            let identifier = identifiers.entry((column, kind)).or_insert_with(|| {
                NSString::from_str(&format!("cgs.reusable.{factory}.{column}.{kind}"))
            });
            let cell = CollectionCell::dequeue(table, identifier);
            cell.configure(
                || construct(&Ui::new(table.mtm()), column, kind),
                |cell| bind(cell, item, column, row),
            );
            cell.into_super().into_super()
        }));
        self.bridge.reload(&self.native);
        self
    }

    pub fn set_rows_if_changed(&self, rows: Vec<T>)
    where T: PartialEq {
        if *self.rows.borrow() != rows {
            self.set_rows(rows);
        }
    }

    pub fn rows(self, rows: Vec<T>) -> Self {
        self.set_rows(rows);
        self
    }

    pub fn set_rows(&self, rows: Vec<T>) {
        *self.rows.borrow_mut() = rows;
        self.bridge.reload(&self.native);
    }

    pub fn selection(&self) -> Option<usize> { usize::try_from(self.native.selectedRow()).ok() }

    /// A copy of the row at `index`, as last set.
    pub fn row(&self, index: usize) -> Option<T>
    where T: Clone {
        self.rows.borrow().get(index).cloned()
    }

    /// A copy of the selected row.
    pub fn selected_row(&self) -> Option<T>
    where T: Clone {
        self.row(self.selection()?)
    }

    /// Headerless source-list styling for navigation and search results.
    pub fn source_list(self) -> Self {
        self.native.setHeaderView(None);
        self.native.setFloatsGroupRows(false);
        self.native.setStyle(NSTableViewStyle::SourceList);
        self.ns_scroll_view().setDrawsBackground(false);
        self
    }

    pub fn scroll_to(&self, row: usize) { self.native.scrollRowToVisible(row as isize); }

    /// Redraw rows after external data their cells read has changed.
    pub fn reload(&self) { self.native.reloadData(); }

    pub fn set_selected(&self, index: Option<usize>) {
        if self.selection() == index {
            return;
        }
        if let Some(index) = index.filter(|i| *i < self.rows.borrow().len()) {
            self.native.selectRowIndexes_byExtendingSelection(
                &NSIndexSet::indexSetWithIndex(index),
                false,
            );
        } else {
            unsafe {
                self.native.deselectAll(None);
            }
        }
    }

    pub fn on_select_item(self, mut f: impl FnMut(Option<T>) + 'static) -> Self
    where T: Clone {
        let rows = self.rows.clone();
        *self.bridge.ivars().selection.borrow_mut() = Some(Box::new(move |index| {
            let item = index.and_then(|i| rows.borrow().get(i).cloned());
            f(item);
        }));
        self
    }

    pub fn on_select(self, f: impl FnMut(Option<usize>) + 'static) -> Self {
        self.set_on_select(f);
        self
    }

    pub fn set_on_select(&self, f: impl FnMut(Option<usize>) + 'static) {
        *self.bridge.ivars().selection.borrow_mut() = Some(Box::new(f));
    }

    /// Use AppKit source-list section rows and intrinsic per-item heights.
    pub fn group_rows(self, group: impl Fn(&T) -> bool + 'static) -> Self {
        let rows = self.rows.clone();
        *self.bridge.ivars().table_groups.borrow_mut() =
            Box::new(move |row| group(&rows.borrow()[row]));
        self
    }

    pub fn row_heights(self, height: impl Fn(&T) -> f64 + 'static) -> Self {
        let rows = self.rows.clone();
        *self.bridge.ivars().row_height.borrow_mut() =
            Some(Box::new(move |row| height(&rows.borrow()[row])));
        self
    }

    pub fn selectable(self, f: impl Fn(&T) -> bool + 'static) -> Self {
        let rows = self.rows.clone();
        *self.bridge.ivars().selectable.borrow_mut() =
            Box::new(move |row| rows.borrow().get(row).is_some_and(&f));
        self
    }

    pub fn on_double_click(self, f: impl FnMut(usize) + 'static) -> Self {
        self.set_on_double_click(f);
        self
    }

    pub fn set_on_double_click(&self, mut f: impl FnMut(usize) + 'static) {
        self.double.set(move |sender| {
            if let Some(table) = sender.downcast_ref::<NSTableView>() {
                if let Ok(row) = usize::try_from(if table.clickedRow() >= 0 {
                    table.clickedRow()
                } else {
                    table.selectedRow()
                }) {
                    f(row);
                }
            }
        });
    }

    pub fn context_menu(self, menu: crate::ui::menu::Menu) -> Self {
        self.set_context_menu(menu);
        self
    }

    pub fn set_context_menu(&self, menu: crate::ui::menu::Menu) {
        let table = objc2::rc::Weak::new(&*self.native);
        let native_menu = objc2::rc::Weak::new(menu.ns_menu());
        let menu = menu.on_tracking(move |opening| {
            if !opening {
                return;
            }
            if let (Some(table), Some(menu)) = (table.load(), native_menu.load()) {
                let row = table.clickedRow();
                if row >= 0 {
                    table.selectRowIndexes_byExtendingSelection(
                        &NSIndexSet::indexSetWithIndex(row as usize),
                        false,
                    );
                }
                for item in menu.itemArray() {
                    item.setEnabled(row >= 0);
                }
            }
        });
        unsafe {
            self.native.setMenu(Some(menu.ns_menu()));
        }
        *self.menu.borrow_mut() = Some(menu);
    }

    pub fn reorderable(self, value: bool) -> Self {
        self.bridge.ivars().reorderable.set(value);
        self.native.registerForDraggedTypes(&NSArray::from_slice(&[&*drag_type()]));
        self.native.setDraggingSourceOperationMask_forLocal(NSDragOperation::Move, true);
        self
    }

    pub fn on_reorder(self, mut f: impl FnMut(usize, usize) + 'static) -> Self {
        let rows = self.rows.clone();
        *self.bridge.ivars().reorder.borrow_mut() = Some(Box::new(move |from, to| {
            let value = rows.borrow_mut().remove(from);
            rows.borrow_mut().insert(to, value);
            f(from, to);
        }));
        self
    }

    pub fn ns_table_view(&self) -> &NSTableView { &self.native }

    pub fn ns_scroll_view(&self) -> &NSScrollView { self.scroll.ns_scroll_view() }
}
impl<T: 'static> NativeView for Table<T> {
    fn ns_view(&self) -> &NSView { self.scroll.ns_view() }
}
impl<T: 'static> Drop for Table<T> {
    fn drop(&mut self) {
        unsafe {
            self.native.setDataSource(None);
            self.native.setDelegate(None);
            self.native.setTarget(None);
            self.native.setDoubleAction(None);
        }
    }
}

pub struct List<T: 'static>(Table<T>);
impl<T: 'static> List<T> {
    pub fn new(ui: &Ui, label: impl Fn(&T) -> String + 'static) -> Self {
        let table = Table::new(ui)
            .column("item", "", 240.0)
            .reusable_cells(
                |_, _| 0,
                |ui, _, _| Label::new(ui, ""),
                move |cell, item, _, _| cell.set_text(&label(item)),
            );
        table.native.setHeaderView(None);
        Self(table)
    }

    pub fn items(self, items: Vec<T>) -> Self { Self(self.0.rows(items)) }

    pub fn set_items(&self, items: Vec<T>) { self.0.set_rows(items); }

    pub fn on_select(self, f: impl FnMut(Option<usize>) + 'static) -> Self {
        Self(self.0.on_select(f))
    }

    pub fn selection(&self) -> Option<usize> { self.0.selection() }

    pub fn set_selected(&self, index: Option<usize>) { self.0.set_selected(index); }

    pub fn ns_table_view(&self) -> &NSTableView { self.0.ns_table_view() }

    pub fn defer_scrolling(&self) { self.0.scroll.defer_scrolling(); }
}
impl<T: 'static> NativeView for List<T> {
    fn ns_view(&self) -> &NSView { self.0.ns_view() }
}

pub struct EditableList<T: 'static> {
    stack: VStack,
    list: SettingsList<T>,
    controls: AddRemoveControl,
    selection: Rc<RefCell<Option<Selection>>>,
}
impl<T: 'static> EditableList<T> {
    pub fn new(ui: &Ui, label: impl Fn(&T) -> String + 'static) -> Self {
        let controls = AddRemoveControl::new(ui);
        controls.show_add(false);
        controls.set_remove_enabled(false);
        let selection: Rc<RefCell<Option<Selection>>> = Rc::new(RefCell::new(None));
        let cb = selection.clone();
        let remove = Weak::new(controls.remove_button());
        let list = SettingsList::new(ui, label, |_| String::new()).fit_content(220.0).on_select(
            move |index| {
                if let Some(remove) = remove.load() {
                    remove.setEnabled(index.is_some());
                }
                if let Ok(mut f) = cb.try_borrow_mut() {
                    if let Some(f) = f.as_mut() {
                        f(index);
                    }
                }
            },
        );
        let stack = VStack::new(ui);
        stack.ns_stack_view().addArrangedSubview(list.ns_view());
        crate::ui::view::prepare(list.ns_view());
        list.ns_view()
            .widthAnchor()
            .constraintEqualToAnchor(&stack.ns_view().widthAnchor())
            .setActive(true);

        stack.ns_stack_view().addArrangedSubview(controls.ns_view());
        Self {
            stack,
            list,
            controls,
            selection,
        }
    }

    /// Let the enclosing settings page scroll the entire collection.
    pub fn full_length(mut self) -> Self {
        self.list = self.list.full_length();
        self
    }

    pub fn items(self, items: Vec<T>) -> Self {
        self.list.set_rows(items);
        self
    }

    pub fn set_items(&self, items: Vec<T>) {
        self.list.set_rows(items);
        self.controls.set_remove_enabled(self.list.selection().is_some());
    }

    pub fn reorderable(mut self, value: bool) -> Self {
        self.list = self.list.reorderable(value);
        self
    }

    pub fn on_reorder(mut self, f: impl FnMut(usize, usize) + 'static) -> Self {
        self.list = self.list.on_reorder(f);
        self
    }

    pub fn on_add(mut self, f: impl FnMut() + 'static) -> Self {
        self.controls.show_add(true);
        self.controls = self.controls.on_add(f);
        self
    }

    pub fn on_remove(mut self, mut f: impl FnMut(usize) + 'static) -> Self {
        let table = Weak::new(self.list.ns_table_view());
        self.controls = self.controls.on_remove(move || {
            if let Some(t) = table.load() {
                if let Ok(i) = usize::try_from(t.selectedRow()) {
                    f(i);
                }
            }
        });
        self
    }

    pub fn on_remove_item(self, mut remove: impl FnMut(usize, T) + 'static) -> Self
    where T: Clone {
        let rows = self.list.rows.clone();
        self.on_remove(move |index| {
            let item = rows.borrow().get(index).cloned();
            if let Some(item) = item {
                remove(index, item);
            }
        })
    }

    pub fn on_select(self, f: impl FnMut(Option<usize>) + 'static) -> Self {
        *self.selection.borrow_mut() = Some(Box::new(f));
        self
    }

    pub fn set_selected(&self, index: Option<usize>) {
        self.list.set_selected(index);
        self.controls.set_remove_enabled(self.list.selection().is_some());
    }

    pub fn selection(&self) -> Option<usize> { self.list.selection() }

    pub fn ns_table_view(&self) -> &NSTableView { self.list.ns_table_view() }
}
impl<T: 'static> NativeView for EditableList<T> {
    fn ns_view(&self) -> &NSView { self.stack.ns_view() }
}
