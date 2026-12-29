//! A settings page's live preview, above a status line and a Replay button.
use std::rc::Rc;

use objc2_app_kit::{NSBox, NSColor, NSControlSize, NSFocusRingType, NSStackViewDistribution};

use crate::ui::controls::Button;
use crate::ui::layout::{GroupBox, HStack, uniform_insets};
use crate::ui::settings::Section;
use crate::ui::style::Font;
use crate::ui::text::Caption;
use crate::ui::view::{NativeControl, NativeView};
use crate::ui::{Insets, Ui};

/// One illustration, or several side by side at equal widths.
pub struct PreviewStage {
    ui: Ui,
    height: f64,
    tooltip: String,
    cards: Vec<Button>,
    caption: Rc<Caption>,
    replay: Button,
    on_replay: Rc<dyn Fn()>,
}
impl PreviewStage {
    /// Cards hold `height` points and explain a click with `tooltip`. `replay_label` names
    /// the Replay button for accessibility.
    pub fn new(ui: &Ui, height: f64, tooltip: &str, replay_label: &str) -> Self {
        let replay = Button::new(ui, "Replay").symbol_with_title("play.fill").borderless();
        replay.control_size(NSControlSize::Small);
        replay.ns_button().setFont(Some(&Font::caption()));
        replay.accessibility_label(replay_label);
        Self {
            ui: *ui,
            height,
            tooltip: tooltip.to_owned(),
            cards: Vec::new(),
            caption: Rc::new(Caption::single_line(ui, "")),
            replay,
            on_replay: Rc::new(|| {}),
        }
    }

    /// Add a card with `view` at its center. The caller keeps the view's wrapper.
    pub fn card(mut self, label: &str, view: &impl NativeView) -> Self {
        let button = Button::new(&self.ui, "").borderless();
        button.accessibility_label(label);
        button.tooltip(&self.tooltip);
        button.ns_button().setFocusRingType(NSFocusRingType::Exterior);
        button.height(self.height);
        let (parent, view) = (button.ns_view(), view.ns_view());
        parent.addSubview(view);
        let x = view.centerXAnchor().constraintEqualToAnchor(&parent.centerXAnchor());
        let y = view.centerYAnchor().constraintEqualToAnchor(&parent.centerYAnchor());
        x.setActive(true);
        y.setActive(true);
        self.cards.push(button);
        self
    }

    /// Called for a click on any card, and by the Replay button.
    pub fn on_replay(mut self, f: impl Fn() + 'static) -> Self {
        self.on_replay = Rc::new(f);
        self
    }

    /// The status line, for updating it once the stage is on a page.
    pub fn caption(&self) -> Rc<Caption> { self.caption.clone() }

    pub fn set_caption(&self, text: &str) { self.caption.set_text(text); }

    pub fn into_section(self) -> Section {
        let ui = self.ui;
        let side = if self.cards.len() == 1 { 16.0 } else { 20.0 };
        let insets = Insets { left: side, right: side, ..uniform_insets(20.0) };
        let equal = NSStackViewDistribution::FillEqually;
        let stage = HStack::new(&ui).spacing(12.0).distribution(equal);
        let replay = |button: Button| {
            let f = self.on_replay.clone();
            button.on_click(move || f())
        };
        for card in self.cards {
            let card = GroupBox::with_insets(&ui, replay(card), insets);
            let surface = card.ns_view().downcast_ref::<NSBox>().unwrap();
            surface.setFillColor(&NSColor::underPageBackgroundColor());
            stage.add(card);
        }
        let footer = HStack::new(&ui).push(self.caption).spacer(&ui).push(replay(self.replay));
        Section::form(&ui, "").content(stage).footer(footer)
    }
}
